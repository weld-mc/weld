//! `weld-mod`: what a Weld mod is written against (design: docs/design/wasm.md §3).
//!
//! The same source builds two ways:
//! - **as a WebAssembly package** (`weld mod build <dir>`): this crate, calling the server through the
//!   `weld:api` interface (`mods/steel/weld_api/src/wit/weld.wit`);
//! - **woven into the server**: Weld generates a `weld_mod` module with the same names, backed by
//!   `weld_api` directly. A mod's `use weld_mod::prelude::*;` works in both.
//!
//! ```ignore
//! use weld_mod::prelude::*;
//!
//! pub fn register(reg: &mut Registrar) {
//!     let block = reg.block("glow_block").copy_of("minecraft:glowstone").strength(1.0).register();
//!     reg.block_item(block);
//! }
//!
//! weld_mod::export!(register);
//! ```
//!
//! Only what both forms can do is here. `configure`, `sound`, `block_behavior` and `item_behavior` take
//! SteelMC's own types, so they exist for woven mods only (a package that uses them doesn't compile).

#[doc(hidden)]
#[allow(clippy::too_many_arguments, reason = "the made code passes a position as three")]
pub mod bindings {
    wit_bindgen::generate!({
        path: "../../mods/steel/weld_api/src/wit",
        world: "weld-mod",
        pub_export_macro: true,
        export_macro_name: "__export_world",
        default_bindings_module: "weld_mod::bindings",
    });
}

use bindings::weld::api::{hooks as host_hooks, log as host_log, loot as wire, registrar as host};

/// Declared drops: `Loot`, its conditions (`correct_tool()`, `silk_touch()`, ...), `Tier` and `Tool`. The
/// same file the server compiles for woven mods, so both forms build the same `Loot`.
#[path = "../../../mods/steel/weld_api/src/loot_model.rs"]
pub mod loot;

/// A block's own states and shape: the same file as the server's (`weld_api/src/block_states.rs`).
#[path = "../../../mods/steel/weld_api/src/block_states.rs"]
mod block_states;

/// A set's and a wood's words: the same file as the server's (`weld_api/src/set_model.rs`).
#[path = "../../../mods/steel/weld_api/src/set_model.rs"]
mod set_model;

/// More events (step9l.md, 6): `reg.on_explosion(|ev| { ev.spare_all_blocks(); Verdict::Allow })`. What a handler changes in `ev.world()`, or on an
/// entity, is done when the server's tick ends.
pub mod happenings {
    use super::events::Verdict;
    use super::events_ii::EntityView;
    use super::hooks::{Face, Held, Pos, State, World, host_pos, pos};
    use super::asking::face;
    use super::host_hooks as host;

    /// An event's type over [`Happening`], with the calls all have.
    macro_rules! event {
        ($(#[$doc:meta])* $name:ident) => {
            $(#[$doc])*
            pub struct $name<'a>(pub(crate) &'a host::Happening);

            impl $name<'_> {
                /// The world, to ask anything; what's changed there is done when the server's tick ends.
                #[must_use]
                pub fn world(&self) -> World {
                    World(self.0.world())
                }
                /// Whether a mod's change caused it: one that adds more of the same skips its own.
                #[must_use]
                pub fn by_mod(&self) -> bool {
                    self.0.by_mod()
                }
            }
        };
    }

    fn who(ev: &host::Happening) -> EntityView {
        EntityView(ev.who().expect("this event has one"))
    }

    event!(
        /// What `on_block_place` handlers get: a player is about to place a block.
        PlaceEvent
    );
    impl PlaceEvent<'_> {
        #[must_use]
        pub fn player(&self) -> EntityView {
            who(self.0)
        }
        /// Where; the lower half of two.
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// All it will take up: both halves of a door or a bed.
        #[must_use]
        pub fn positions(&self) -> Vec<Pos> {
            self.0.blocks().into_iter().map(pos).collect()
        }
        /// The block that will stand there.
        #[must_use]
        pub fn state(&self) -> State {
            State::from(self.0.state())
        }
        /// The item it's placed from.
        #[must_use]
        pub fn held(&self) -> Held {
            Held(self.0.item())
        }
    }

    event!(
        /// What `on_explosion` handlers get: its blocks are chosen, and nothing has happened yet. What mods spare adds up.
        ExplosionEvent
    );
    impl ExplosionEvent<'_> {
        /// Its middle.
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// 4 for TNT, 3 for a creeper.
        #[must_use]
        pub fn power(&self) -> f32 {
            self.0.number() as f32
        }
        /// What went off: a creeper, a lit TNT; `None` for a bed or a mod's.
        #[must_use]
        pub fn source(&self) -> Option<EntityView> {
            self.0.who().map(EntityView)
        }
        /// Whose doing it is: the creeper, or who lit the TNT.
        #[must_use]
        pub fn by(&self) -> Option<EntityView> {
            self.0.by().map(EntityView)
        }
        /// The blocks it will break; none for one that breaks nothing.
        #[must_use]
        pub fn blocks(&self) -> Vec<Pos> {
            self.0.blocks().into_iter().map(pos).collect()
        }
        /// The entities it reaches.
        #[must_use]
        pub fn entities(&self) -> Vec<EntityView> {
            self.0.entities().into_iter().map(EntityView).collect()
        }
        /// These blocks stay.
        pub fn spare(&self, blocks: impl IntoIterator<Item = Pos>) {
            self.0.spare(&blocks.into_iter().map(host_pos).collect::<Vec<_>>());
        }
        /// All blocks stay; it still hurts.
        pub fn spare_all_blocks(&self) {
            self.0.spare_all_blocks();
        }
        /// It neither hurts nor pushes this one.
        pub fn spare_entity(&self, entity: &EntityView) {
            self.0.spare_entity(&entity.uuid());
        }
    }

    event!(
        /// What `on_entity_spawn` handlers get: a creature is about to be in the world.
        SpawnEvent
    );
    impl SpawnEvent<'_> {
        /// The creature. It isn't in the world yet, so it can be asked but not changed.
        #[must_use]
        pub fn entity(&self) -> EntityView {
            who(self.0)
        }
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// How it comes: `"natural"`, `"spawn_egg"`, `"spawner"`, `"command"`, `"breeding"`, `"conversion"` (a pig struck by lightning), `"mod"`
        /// (`world.spawn(..)`), or `"other"`.
        #[must_use]
        pub fn reason(&self) -> String {
            self.0.word()
        }
    }

    event!(
        /// What `on_entity_despawn` handlers get: a mob is about to go because nobody is near.
        DespawnEvent
    );
    impl DespawnEvent<'_> {
        #[must_use]
        pub fn entity(&self) -> EntityView {
            who(self.0)
        }
    }

    event!(
        /// What `on_pickup` handlers get: a player, or a mob, is about to pick something up.
        PickupEvent
    );
    impl PickupEvent<'_> {
        /// Who.
        #[must_use]
        pub fn entity(&self) -> EntityView {
            who(self.0)
        }
        /// The item; air for experience.
        #[must_use]
        pub fn item(&self) -> Held {
            Held(self.0.item())
        }
        /// The experience in an orb; 0 for an item.
        #[must_use]
        pub fn xp(&self) -> i32 {
            self.0.number() as i32
        }
        /// What lies there: a dropped item, an arrow or an orb.
        #[must_use]
        pub fn thing(&self) -> Option<EntityView> {
            self.0.other().map(EntityView)
        }
    }

    event!(
        /// What `on_item_dropped` handlers get: a player threw something.
        DroppedEvent
    );
    impl DroppedEvent<'_> {
        #[must_use]
        pub fn player(&self) -> EntityView {
            who(self.0)
        }
        #[must_use]
        pub fn item(&self) -> Held {
            Held(self.0.item())
        }
        /// The item in the world.
        #[must_use]
        pub fn thing(&self) -> Option<EntityView> {
            self.0.other().map(EntityView)
        }
    }

    event!(
        /// What `on_eaten` handlers get: a player has eaten or drunk something up.
        EatenEvent
    );
    impl EatenEvent<'_> {
        #[must_use]
        pub fn player(&self) -> EntityView {
            who(self.0)
        }
        /// What it was, one of it.
        #[must_use]
        pub fn item(&self) -> Held {
            Held(self.0.item())
        }
    }

    event!(
        /// What `on_crafted` handlers get: a player took what a crafting grid, a furnace, a stonecutter or the like made.
        CraftedEvent
    );
    impl CraftedEvent<'_> {
        #[must_use]
        pub fn player(&self) -> EntityView {
            who(self.0)
        }
        /// What was made, and how many; by shift-click, an event for each time.
        #[must_use]
        pub fn item(&self) -> Held {
            Held(self.0.item())
        }
    }

    event!(
        /// What `on_projectile_hit` handlers get: something thrown or shot is about to hit. Cancelled, it flies on through an entity. At a block it is
        /// gone; an arrow sticks there, but the block doesn't notice.
        ProjectileHitEvent
    );
    impl ProjectileHitEvent<'_> {
        #[must_use]
        pub fn projectile(&self) -> EntityView {
            who(self.0)
        }
        /// Who threw or shot it.
        #[must_use]
        pub fn by(&self) -> Option<EntityView> {
            self.0.by().map(EntityView)
        }
        /// The entity it hits.
        #[must_use]
        pub fn entity(&self) -> Option<EntityView> {
            self.0.other().map(EntityView)
        }
        /// The block it hits, and which side of it.
        #[must_use]
        pub fn block(&self) -> Option<(Pos, Face)> {
            self.0.face().map(|side| (pos(self.0.pos()), face(side)))
        }
    }

    event!(
        /// What `on_sleep` handlers get: a player is about to lie down.
        SleepEvent
    );
    impl SleepEvent<'_> {
        #[must_use]
        pub fn player(&self) -> EntityView {
            who(self.0)
        }
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
    }

    event!(
        /// What `on_woke` handlers get: a player got up.
        WokeEvent
    );
    impl WokeEvent<'_> {
        #[must_use]
        pub fn player(&self) -> EntityView {
            who(self.0)
        }
        /// Where they slept.
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// Whether they slept long enough for the night to pass.
        #[must_use]
        pub fn slept_well(&self) -> bool {
            self.0.on()
        }
    }

    event!(
        /// What `on_piston` handlers get: a piston is about to push or pull. A refused pull leaves the block; the arm comes back.
        PistonEvent
    );
    impl PistonEvent<'_> {
        /// The piston.
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// Which way the blocks go.
        #[must_use]
        pub fn direction(&self) -> Face {
            self.0.face().map_or(Face::Up, face)
        }
        /// The blocks it moves or breaks, where they are now.
        #[must_use]
        pub fn blocks(&self) -> Vec<Pos> {
            self.0.blocks().into_iter().map(pos).collect()
        }
        /// Whether it pushes; otherwise a sticky one pulls.
        #[must_use]
        pub fn pushes(&self) -> bool {
            self.0.on()
        }
    }

    event!(
        /// What `on_fluid_flow` handlers get: water or lava is about to flow into a block.
        FlowEvent
    );
    impl FlowEvent<'_> {
        /// Where it comes from.
        #[must_use]
        pub fn from(&self) -> Pos {
            pos(self.0.from_pos())
        }
        /// Where it goes.
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// The fluid, as its block: `ev.state().is("minecraft:lava")`.
        #[must_use]
        pub fn state(&self) -> State {
            State::from(self.0.state())
        }
    }

    /// `on_piston` and `on_fluid_flow` can be about a chunk's border alone.
    pub struct Across {
        kind: host::Happens,
        hook: u32,
        across: bool,
    }

    impl Across {
        pub(crate) fn new(kind: host::Happens, handler: impl Fn(&host::Happening) -> Verdict + Send + Sync + 'static) -> Self {
            Self { kind, hook: store(handler), across: false }
        }
        /// Asked only when it goes over a chunk's border: for land that belongs to someone by the chunk. Much cheaper for fluids.
        pub fn across_chunks_only(mut self) {
            self.across = true;
        }
    }

    impl Drop for Across {
        fn drop(&mut self) {
            super::host::on_happening(self.kind, self.across, self.hook);
        }
    }

    type Handler = Box<dyn Fn(&host::Happening) -> Verdict + Send + Sync>;

    thread_local! {
        static HOOKS: std::cell::RefCell<Vec<Handler>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    pub(crate) fn store(handler: impl Fn(&host::Happening) -> Verdict + Send + Sync + 'static) -> u32 {
        HOOKS.with_borrow_mut(|v| {
            v.push(Box::new(handler));
            u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
        })
    }

    pub(crate) fn add(kind: host::Happens, across: bool, handler: impl Fn(&host::Happening) -> Verdict + Send + Sync + 'static) {
        super::host::on_happening(kind, across, store(handler));
    }

    #[doc(hidden)]
    pub fn __call_happening(n: u32, ev: &host::Happening) -> host::Verdict {
        let ran = HOOKS.with_borrow(|v| v.get(n as usize).map(|h| h(ev)));
        match ran.unwrap_or_else(|| panic!("the server asked for event handler {n}, which this mod never registered")) {
            Verdict::Allow => host::Verdict::Allow,
            Verdict::Cancel => host::Verdict::Cancel,
        }
    }
}

/// Asking the world and its entities (step9l.md): `ctx.world().is_day()`, `.biome(pos)`, `.entities_near(pos, 8.0).players().list()`,
/// `ctx.player().looks_at(5.0)`, `.food()`; and more to change: `.explosion(pos, 3.0).explode()`, `.push(0.0, 0.5, 0.0)`.
pub mod asking {
    use super::events_ii::EntityView;
    use super::hooks::{Face, Pos, World, host_pos, pos};
    use super::host_hooks as host;

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/asking_model.rs"]
    mod words;
    pub use words::{GameMode, Vec3};

    const fn vec3((x, y, z): host::Vec3) -> Vec3 {
        Vec3::new(x, y, z)
    }
    /// The middle of a block's floor: where something that's gone was, about.
    fn corner(at: Pos) -> Vec3 {
        Vec3::new(f64::from(at.x) + 0.5, f64::from(at.y), f64::from(at.z) + 0.5)
    }
    pub(crate) const fn face(side: host::Face) -> Face {
        match side {
            host::Face::Down => Face::Down,
            host::Face::Up => Face::Up,
            host::Face::North => Face::North,
            host::Face::South => Face::South,
            host::Face::West => Face::West,
            host::Face::East => Face::East,
        }
    }

    impl World {
        /// The time of day, 0 to 23999: 0 is sunrise, 6000 noon, 13000 nightfall, 18000 midnight. Where time stands still, as in the
        /// Nether and the End, always the same.
        #[must_use]
        pub fn time(&self) -> i32 {
            self.sky().time
        }
        /// How many days have gone by.
        #[must_use]
        pub fn day(&self) -> i64 {
            self.sky().day
        }
        /// How many ticks this world has run: it only grows, also when someone sets the time. For "again in a minute", keep
        /// `age() + 1200`.
        #[must_use]
        pub fn age(&self) -> i64 {
            self.sky().age
        }
        /// Whether it's day, as for beds and monsters: not in a thunderstorm, nor where time stands still.
        #[must_use]
        pub fn is_day(&self) -> bool {
            self.sky().is_day
        }
        /// Whether it rains (or snows) in this world. Deserts stay dry: `sees_sky` and `biome` say more of a place.
        #[must_use]
        pub fn is_raining(&self) -> bool {
            self.sky().raining
        }
        #[must_use]
        pub fn is_thundering(&self) -> bool {
            self.sky().thundering
        }
        fn sky(&self) -> host::Sky {
            self.0.sky()
        }
        /// How light it is at a block now, 0 to 15, of lamps and the sky. Inside a solid block it's dark: ask the one beside it.
        #[must_use]
        pub fn light(&self, pos: Pos) -> u8 {
            self.0.light(host_pos(pos)).0
        }
        /// The light of lamps, fire and the like only.
        #[must_use]
        pub fn block_light(&self, pos: Pos) -> u8 {
            self.0.light(host_pos(pos)).1
        }
        /// Whether nothing is over it but sky and glass.
        #[must_use]
        pub fn sees_sky(&self, pos: Pos) -> bool {
            self.0.light(host_pos(pos)).2
        }
        /// The biome there, `"minecraft:plains"`; `None` where the land isn't loaded.
        #[must_use]
        pub fn biome(&self, pos: Pos) -> Option<String> {
            self.0.biome(host_pos(pos))
        }
        /// The height of the first free block above the ground of a column, water and trees' trunks counting as ground, their leaves not.
        /// `None` where the land isn't loaded, or there is no ground.
        #[must_use]
        pub fn ground(&self, x: i32, z: i32) -> Option<i32> {
            self.0.ground(x, z)
        }
        /// Whether the land there is loaded: blocks elsewhere can't be read or changed.
        #[must_use]
        pub fn is_loaded(&self, pos: Pos) -> bool {
            self.0.is_loaded(host_pos(pos))
        }
        /// The dimension, `"minecraft:overworld"`.
        #[must_use]
        pub fn dimension(&self) -> String {
            self.0.dimension()
        }
        /// The entities within `blocks` of a block's middle, at most 128 blocks, nearest first:
        /// `world.entities_near(pos, 8.0).of("#minecraft:undead").list()`. Whoever asks is among them; players in spectator mode aren't.
        pub fn entities_near(&self, pos: Pos, blocks: f64) -> Nearby<'_> {
            Nearby { world: &self.0, at: host_pos(pos), blocks, of: None }
        }
        /// An explosion in a block's middle, when the hook returns: `world.explosion(pos, 3.0).by(&player).explode()`. TNT has power 4, a
        /// charged creeper 6; at most 32.
        pub fn explosion(&self, pos: Pos, power: f32) -> Explosion<'_> {
            Explosion { world: &self.0, at: host_pos(pos), blast: host::Blast { power, fire: false, spares_blocks: false, by: None } }
        }
        /// Grows the plant there as one use of bone meal would, when the hook returns; nothing for what bone meal does nothing to.
        pub fn grow(&self, pos: Pos) {
            self.0.grow(host_pos(pos));
        }
        /// Moves on to a time of day (0 to 23999), when the hook returns: always forward, so `day()` never goes back. Only this
        /// dimension; nothing where time stands still.
        pub fn set_time(&self, time: i32) {
            self.0.set_time(time);
        }
        /// Starts or ends rain, when the hook returns, for as long as vanilla's rain or dry weather lasts. Ending it ends thunder too.
        pub fn set_raining(&self, raining: bool) {
            self.0.set_raining(raining);
        }
        /// Starts a thunderstorm, or calms one to rain, when the hook returns.
        pub fn set_thundering(&self, thundering: bool) {
            self.0.set_thundering(thundering);
        }
        /// Searches for the nearest biome, `"minecraft:desert"` or `"#minecraft:is_ocean"`, within 6400 blocks, for a player; the answer comes
        /// to `on_found` a moment later. `false` when it isn't started: a player has one search at a time, a mod eight; or there's no such biome.
        pub fn find_biome(&self, search: &ModSearch, biome: &str, from: Pos, player: &EntityView) -> bool {
            self.0.find_biome(search.0, biome, host_pos(from), &player.uuid())
        }
        /// The same for a structure, `"minecraft:village_plains"`, `"#minecraft:village"`, or a mod's own, as far as `/locate` goes.
        pub fn find_structure(&self, search: &ModSearch, structure: &str, from: Pos, player: &EntityView) -> bool {
            self.0.find_structure(search.0, structure, host_pos(from), &player.uuid())
        }
        /// The loot table a chest or the like still waits to be filled from, `"minecraft:chests/simple_dungeon"`; `None` once someone opened it.
        #[must_use]
        pub fn loot_table(&self, pos: Pos) -> Option<String> {
            self.0.loot_table(host_pos(pos))
        }
        /// Gives a player what a loot table rolls for them, when the hook returns, as a chest at `pos` would: with `loot_table` and saved data
        /// of who had theirs, a chest with loot for each player. What doesn't fit drops at their feet. Mods' `on_loot` sees it, as any loot.
        pub fn give_loot(&self, table: &str, pos: Pos, player: &EntityView) {
            self.0.give_loot(table, host_pos(pos), &player.uuid());
        }
        /// Has a player pick a block up, with all that's in it, when the hook returns. Nothing happens when they carry something there already,
        /// or it can't be taken: bedrock and the like, a liquid, a half of a door or a bed.
        pub fn pick_up_block(&self, pos: Pos, carried: &ModCarried, player: &EntityView) {
            self.0.pick_up_block(host_pos(pos), &carried.0, &player.uuid());
        }
        /// Has a player put down what they carry, when the hook returns: a block turned to face them, a creature on its feet. Only where
        /// there's room: `carried.what(player)` says next time whether it's gone.
        pub fn put_down(&self, carried: &ModCarried, player: &EntityView, pos: Pos) {
            self.0.put_down(&carried.0, &player.uuid(), host_pos(pos));
        }
    }

    impl EntityView {
        /// Has a player pick it up, when the hook returns, as `World::pick_up_block`. Not players.
        pub fn pick_up(&self, carried: &ModCarried, player: &EntityView) {
            host::pick_up_entity(&self.uuid(), &carried.0, &player.uuid());
        }
    }

    /// A place on a player for one block or creature (`Registrar::carried`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ModCarried(pub(crate) String);

    impl ModCarried {
        /// What the player carries there, `"minecraft:chest"`, `"minecraft:pig"`; `None` for nothing.
        #[must_use]
        pub fn what(&self, player: &EntityView) -> Option<String> {
            host::carried(&player.uuid(), &self.0)
        }
    }

    /// A mod's handler of what its searches find (`Registrar::on_found`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ModSearch(pub(crate) u32);

    /// What `on_found` hooks get: the player searched for, as other events of a player have it, and the answer.
    pub struct FoundEvent<'a> {
        ctx: super::messages::MessageContext<'a>,
        what: String,
        found: Option<(Pos, String)>,
    }

    impl<'a> std::ops::Deref for FoundEvent<'a> {
        type Target = super::messages::MessageContext<'a>;
        fn deref(&self) -> &super::messages::MessageContext<'a> {
            &self.ctx
        }
    }

    impl FoundEvent<'_> {
        /// What was searched for, as it was asked: `"#minecraft:is_ocean"`.
        #[must_use]
        pub fn what(&self) -> &str {
            &self.what
        }
        /// Where the nearest is; `None` when there's none within reach. A structure's height isn't known.
        #[must_use]
        pub fn found_at(&self) -> Option<Pos> {
            self.found.as_ref().map(|(pos, _)| *pos)
        }
        /// Which of a tag it is, `"minecraft:deep_ocean"`.
        #[must_use]
        pub fn found(&self) -> Option<&str> {
            self.found.as_ref().map(|(_, name)| name.as_str())
        }
    }

    type FoundHook = Box<dyn Fn(&FoundEvent<'_>) + Send + Sync>;

    thread_local! {
        static HOOKS: std::cell::RefCell<Vec<FoundHook>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    pub(crate) fn store(hook: impl Fn(&FoundEvent<'_>) + Send + Sync + 'static) -> ModSearch {
        HOOKS.with_borrow_mut(|v| {
            v.push(Box::new(hook));
            ModSearch(u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks"))
        })
    }

    #[doc(hidden)]
    pub fn __call_found(n: u32, what: String, found: Option<(host::Pos, String)>, ctx: &host::MessageContext) {
        let ev = FoundEvent { ctx: super::messages::MessageContext(ctx), what, found: found.map(|(at, name)| (pos(at), name)) };
        let ran = HOOKS.with_borrow(|v| v.get(n as usize).map(|h| h(&ev)));
        ran.unwrap_or_else(|| panic!("the server asked for search hook {n}, which this mod never registered"));
    }

    /// Entities near a place (`World::entities_near`).
    #[must_use = "`.list()` gives them"]
    pub struct Nearby<'a> {
        world: &'a host::World,
        at: host::Pos,
        blocks: f64,
        of: Option<String>,
    }

    impl Nearby<'_> {
        /// Only one kind, `"minecraft:zombie"`, or those of a tag, `"#minecraft:undead"`.
        pub fn of(mut self, kind: impl AsRef<str>) -> Self {
            self.of = Some(kind.as_ref().to_owned());
            self
        }
        /// Only players.
        pub fn players(self) -> Self {
            self.of("minecraft:player")
        }
        /// The nearest first, at most 256.
        #[must_use]
        pub fn list(self) -> Vec<EntityView> {
            self.world.entities_near(self.at, self.blocks, self.of.as_deref()).into_iter().map(EntityView).collect()
        }
    }

    /// An explosion about to happen (`World::explosion`).
    #[must_use = "it goes off with `.explode()`"]
    pub struct Explosion<'a> {
        world: &'a host::World,
        at: host::Pos,
        blast: host::Blast,
    }

    impl Explosion<'_> {
        /// It leaves fires.
        pub const fn fire(mut self) -> Self {
            self.blast.fire = true;
            self
        }
        /// It hurts and throws about, and breaks nothing.
        pub const fn spares_blocks(mut self) -> Self {
            self.blast.spares_blocks = true;
            self
        }
        /// In whose name it hurts: who gets the kill, and whom animals and monsters turn on. By a mob, it breaks blocks only where the
        /// rule `mob_griefing` lets mobs. It hurts them too.
        pub fn by(mut self, entity: &EntityView) -> Self {
            self.blast.by = Some(entity.0.uuid.clone());
            self
        }
        /// When the hook returns.
        pub fn explode(self) {
            self.world.explode(self.at, &self.blast);
        }
    }

    /// What someone looks at (`EntityView::looks_at`).
    pub enum LookedAt {
        /// A block, and which side of it.
        Block { pos: Pos, face: Face },
        Entity(EntityView),
    }

    impl EntityView {
        /// Where it is, to a fraction of a block: its feet.
        #[must_use]
        pub fn exact_pos(&self) -> Vec3 {
            self.now().map(|n| n.at).map_or_else(|| corner(self.pos()), vec3)
        }
        /// Where its eyes are.
        #[must_use]
        pub fn eye_pos(&self) -> Vec3 {
            self.now().map(|n| n.eyes).map_or_else(|| corner(self.pos()), vec3)
        }
        /// The way it looks, one block long: `e.push_by(e.looking() * 0.5)` is half a block a tick forward.
        #[must_use]
        pub fn looking(&self) -> Vec3 {
            self.now().map(|n| n.looking).map(vec3).unwrap_or_default()
        }
        /// How it moves, in blocks a tick. Players move themselves, so of theirs the server knows little but falls and pushes.
        #[must_use]
        pub fn velocity(&self) -> Vec3 {
            self.now().map(|n| n.velocity).map(vec3).unwrap_or_default()
        }
        /// Pushes it, when the hook returns, in blocks a tick added to how it moves: `e.push(0.0, 0.5, 0.0)` tosses it up a block or so.
        pub fn push(&self, x: f64, y: f64, z: f64) {
            self.push_by(Vec3::new(x, y, z));
        }
        /// The same, by a `Vec3`.
        pub fn push_by(&self, by: Vec3) {
            self.ask(&host::EntityChange::Push((by.x, by.y, by.z)));
        }
        /// The way it's turned, in degrees as F3 shows them: 0 south, 90 west, 180 north, -90 east.
        #[must_use]
        pub fn yaw(&self) -> f32 {
            self.now().map_or(0.0, |n| n.yaw)
        }
        /// How far down it looks, in degrees: 90 straight down, -90 straight up.
        #[must_use]
        pub fn pitch(&self) -> f32 {
            self.now().map_or(0.0, |n| n.pitch)
        }
        /// The nearest block or entity it looks at, within `range` blocks, at most 128. Players reach 4.5.
        #[must_use]
        pub fn looks_at(&self, range: f64) -> Option<LookedAt> {
            host::entity_looks_at(&self.0.uuid, range).map(|seen| match seen {
                host::SeenThing::Block((at, side)) => LookedAt::Block { pos: pos(at), face: face(side) },
                host::SeenThing::Entity(e) => LookedAt::Entity(EntityView(e)),
            })
        }
        #[must_use]
        pub fn is_sneaking(&self) -> bool {
            self.now().is_some_and(|n| n.sneaking)
        }
        #[must_use]
        pub fn is_sprinting(&self) -> bool {
            self.now().is_some_and(|n| n.sprinting)
        }
        #[must_use]
        pub fn is_on_ground(&self) -> bool {
            self.now().is_some_and(|n| n.on_ground)
        }
        #[must_use]
        pub fn is_on_fire(&self) -> bool {
            self.now().is_some_and(|n| n.on_fire)
        }
        /// Sets it on fire for so many ticks, or puts it out with 0, when the hook returns. One that burns longer already goes on; Fire
        /// Protection shortens it.
        pub fn set_on_fire(&self, ticks: i32) {
            self.ask(&host::EntityChange::Burn(ticks));
        }
        /// The name a name tag gave it, or a mod.
        #[must_use]
        pub fn custom_name(&self) -> Option<String> {
            self.now()?.custom_name
        }
        /// Names it as a name tag does, or takes its name away with `None`, when the hook returns. Not players.
        pub fn set_custom_name<'s>(&self, name: impl Into<Option<&'s str>>) {
            self.ask(&host::EntityChange::Name(name.into().map(str::to_owned)));
        }
        /// Takes it away, when the hook returns: no death, no drops. Not players.
        pub fn remove(&self) {
            self.ask(&host::EntityChange::Remove);
        }
        /// Whether it stays when nobody's near, as named mobs do; `true` for what never goes by itself.
        #[must_use]
        pub fn stays(&self) -> bool {
            self.now().is_some_and(|n| n.stays)
        }
        /// Whether a mob stays when nobody's near, when the hook returns. Animals do anyway.
        pub fn set_stays(&self, stays: bool) {
            self.ask(&host::EntityChange::Stays(stays));
        }
        /// How a player plays; `None` for anyone else.
        #[must_use]
        pub fn game_mode(&self) -> Option<GameMode> {
            Some(match self.plays()?.mode {
                host::GameMode::Survival => GameMode::Survival,
                host::GameMode::Creative => GameMode::Creative,
                host::GameMode::Adventure => GameMode::Adventure,
                host::GameMode::Spectator => GameMode::Spectator,
            })
        }
        /// Changes how a player plays, when the hook returns.
        pub fn set_game_mode(&self, mode: GameMode) {
            let mode = match mode {
                GameMode::Survival => host::GameMode::Survival,
                GameMode::Creative => host::GameMode::Creative,
                GameMode::Adventure => host::GameMode::Adventure,
                GameMode::Spectator => host::GameMode::Spectator,
            };
            self.ask(&host::EntityChange::PlayAs(mode));
        }
        /// A player's food, 0 to 20 (ten drumsticks); `None` for anyone else.
        #[must_use]
        pub fn food(&self) -> Option<i32> {
            self.plays().map(|p| p.food)
        }
        /// What a player has left before `food` goes down, at most as much as it.
        #[must_use]
        pub fn saturation(&self) -> Option<f32> {
            self.plays().map(|p| p.saturation)
        }
        /// Feeds a player, when the hook returns: bread is `feed(5, 6.0)`. Below 0 makes them hungry.
        pub fn feed(&self, food: i32, saturation: f32) {
            self.ask(&host::EntityChange::Feed((food, saturation)));
        }
        /// A player's level of experience; `None` for anyone else.
        #[must_use]
        pub fn xp_level(&self) -> Option<i32> {
            self.plays().map(|p| p.xp_level)
        }
        /// Gives a player experience points, when the hook returns, or takes them (below 0).
        pub fn give_xp(&self, points: i32) {
            self.ask(&host::EntityChange::GiveXp(points));
        }
        /// How many of an item, `"minecraft:gold_ingot"`, or of a tag's, `"#minecraft:logs"`, a player has in their inventory, their armour
        /// and off hand included; 0 for anyone else.
        #[must_use]
        pub fn count_items(&self, item: impl AsRef<str>) -> u32 {
            host::count_items(&self.0.uuid, item.as_ref())
        }
        /// Takes up to `n` of them away, when the hook returns. What the hook did before isn't counted yet: ask `count_items` once, take once.
        pub fn take_items(&self, item: impl AsRef<str>, n: u32) {
            self.ask(&host::EntityChange::TakeItems((item.as_ref().to_owned(), n)));
        }
        fn now(&self) -> Option<host::EntityState> {
            host::entity_now(&self.0.uuid)
        }
        fn plays(&self) -> Option<host::PlayerState> {
            host::player_now(&self.0.uuid)
        }
    }
}

/// A block with its stairs, slab and the rest, and a whole kind of wood, from one call each (step9l.md): `reg.block_set("ruby_bricks")
/// .copy_of("minecraft:stone_bricks").stairs().slab().wall().register()`, `reg.wood("gemwood").register()`.
pub mod block_set {
    pub use super::set_model::Piece;
    use super::set_model::{self as words, SetSpec};
    use super::{ModBlock, ModItem, host};

    /// A registered set of blocks (`Registrar::block_set`) or kind of wood (`Registrar::wood`).
    #[derive(Debug, Clone)]
    pub struct ModBlockSet {
        spec: SetSpec,
        /// The first piece's block and item.
        first: (u32, u32),
    }

    impl ModBlockSet {
        fn at(&self, piece: Piece) -> u32 {
            u32::try_from(self.spec.at(piece)).expect("a set has a few pieces")
        }
        /// One of its blocks. Panics when the set hasn't got it.
        #[must_use]
        pub fn block(&self, piece: Piece) -> ModBlock {
            ModBlock(self.first.0 + self.at(piece))
        }
        /// The item of one of its blocks. Panics when the set hasn't got it.
        #[must_use]
        pub fn item(&self, piece: Piece) -> ModItem {
            ModItem(self.first.1 + self.at(piece))
        }
        /// All its blocks.
        pub fn blocks(&self) -> impl Iterator<Item = ModBlock> + '_ {
            self.spec.pieces.iter().map(|p| self.block(*p))
        }
        /// All its items.
        pub fn items(&self) -> impl Iterator<Item = ModItem> + '_ {
            self.spec.pieces.iter().map(|p| self.item(*p))
        }
    }

    /// The set's own old name: each piece had the name that goes with it.
    impl super::Renamed for &ModBlockSet {
        fn rename(self, old_name: &str) {
            for piece in &self.spec.pieces {
                self.block(*piece).rename(&self.spec.name_of(old_name, *piece));
            }
        }
    }

    /// A set being built (`Registrar::block_set`).
    #[must_use = "finish the set with .register()"]
    pub struct SetBuilder {
        spec: SetSpec,
    }

    impl SetBuilder {
        words::set_words!(both);
        words::set_words!(blocks);

        pub(crate) fn new(name: &str) -> Self {
            Self { spec: SetSpec::blocks(name) }
        }
        /// Adds the blocks, each with its item. Mistakes are reported when registration ends.
        pub fn register(self) -> ModBlockSet {
            register(self.spec)
        }
    }

    /// A kind of wood being built (`Registrar::wood`).
    #[must_use = "finish the wood with .register()"]
    pub struct WoodBuilder {
        spec: SetSpec,
    }

    impl WoodBuilder {
        words::set_words!(both);
        words::set_words!(wood);

        pub(crate) fn new(name: &str) -> Self {
            Self { spec: SetSpec::wood(name) }
        }
        /// Adds the blocks, each with its item. Mistakes are reported when registration ends.
        pub fn register(self) -> ModBlockSet {
            register(self.spec)
        }
    }

    fn register(spec: SetSpec) -> ModBlockSet {
        let parts = host::SetParts {
            wood: spec.wood,
            copy_of: spec.copy_of.clone(),
            pieces: spec.pieces.iter().map(|p| wire(*p)).collect(),
            mined: spec.mined.map(|(tool, tier)| (super::wire_tool(tool), super::wire_tier(tier))),
            strength: spec.strength,
            texture: spec.texture.clone(),
            side_texture: spec.side_texture.clone(),
            trees: spec.trees.clone(),
            recipes: spec.recipes,
        };
        let first = host::block_set(&spec.name, &parts);
        ModBlockSet { spec, first }
    }

    const fn wire(piece: Piece) -> host::Piece {
        match piece {
            Piece::Block => host::Piece::Block,
            Piece::Stairs => host::Piece::Stairs,
            Piece::Slab => host::Piece::Slab,
            Piece::Wall => host::Piece::Wall,
            Piece::Fence => host::Piece::Fence,
            Piece::FenceGate => host::Piece::FenceGate,
            Piece::Door => host::Piece::Door,
            Piece::Trapdoor => host::Piece::Trapdoor,
            Piece::Button => host::Piece::Button,
            Piece::PressurePlate => host::Piece::PressurePlate,
            Piece::Log => host::Piece::Log,
            Piece::Wood => host::Piece::Wood,
            Piece::StrippedLog => host::Piece::StrippedLog,
            Piece::StrippedWood => host::Piece::StrippedWood,
            Piece::Leaves => host::Piece::Leaves,
            Piece::Sapling => host::Piece::Sapling,
            Piece::Sign => host::Piece::Sign,
            Piece::WallSign => host::Piece::WallSign,
            Piece::HangingSign => host::Piece::HangingSign,
            Piece::WallHangingSign => host::Piece::WallHangingSign,
        }
    }
}

/// Game events: a player breaking and placing blocks, joining and leaving (`Registrar::on_block_break` and the
/// others; the same as woven mods' `weld_api::events`).
pub mod events {
    use std::cell::RefCell;

    use super::hooks::{Held, Pos, State, World, pos};
    use super::host_hooks as host;

    /// A before event's answer.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Verdict {
        /// Let it happen (and ask the next mod).
        Allow,
        /// Stop it; later mods aren't asked.
        Cancel,
    }

    macro_rules! player {
        () => {
            /// The player's name.
            #[must_use]
            pub fn player_name(&self) -> String {
                self.0.player_name()
            }
            /// The player's id (a UUID).
            #[must_use]
            pub fn player_id(&self) -> String {
                self.0.player_id()
            }
            /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
            #[must_use]
            pub fn allowed(&self, permission: &crate::permissions::Permission) -> bool {
                permission.allows(&self.player_id())
            }
            /// Where it happens.
            #[must_use]
            pub fn pos(&self) -> Pos {
                pos(self.0.pos())
            }
        };
    }

    /// What `on_block_break` handlers get: the block a player is about to break.
    pub struct BreakEvent<'a>(&'a host::BreakEvent);
    impl BreakEvent<'_> {
        /// Whether a mod queued this break (`break_block_as_player`): a vein miner ignores its own.
        #[must_use]
        pub fn by_mod(&self) -> bool {
            self.0.by_mod()
        }
        /// Breaks a block as the player at their next tick, with their tool, drops, events and protection;
        /// checked again then (the same block, the same item in hand). At most 64 wait per player.
        pub fn break_block_as_player(&self, at: Pos) {
            self.0.break_block_as_player(super::hooks::host_pos(at));
        }
        player!();
        /// The player's HUD: the mod's elements (`Registrar::hud`).
        #[must_use]
        pub fn hud(&self) -> super::hud::Hud<'_> {
            super::hud::Hud(self.0)
        }
        /// The block.
        #[must_use]
        pub fn state(&self) -> State {
            State::from(self.0.state())
        }
        /// What's in the player's main hand.
        #[must_use]
        pub fn tool(&self) -> Held {
            Held(self.0.tool())
        }
        /// Sends the player a chat message.
        pub fn tell_player(&self, message: &str) {
            self.0.tell_player(message);
        }
    }

    /// What `on_block_broken` handlers get: a block a player broke (its loot comes right after).
    pub struct BrokenEvent<'a>(&'a host::BrokenEvent);
    impl BrokenEvent<'_> {
        /// The player as an entity, to read and change: `ev.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
        #[must_use]
        pub fn player(&self) -> crate::events_ii::EntityView {
            crate::events_ii::EntityView::player(self.player_id())
        }
        /// Whether a mod queued this break (`break_block_as_player`): a vein miner ignores its own.
        #[must_use]
        pub fn by_mod(&self) -> bool {
            self.0.by_mod()
        }
        /// Breaks a block as the player at their next tick, with their tool, drops, events and protection;
        /// checked again then (the same block, the same item in hand). At most 64 wait per player.
        pub fn break_block_as_player(&self, at: Pos) {
            self.0.break_block_as_player(super::hooks::host_pos(at));
        }
        /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
        pub fn play_sound(&self, sound: impl AsRef<str>) {
            super::host_hooks::play_sound_to(&self.player_id(), sound.as_ref());
        }
        /// Sends `data` to the mod's client part in this player's game, on `channel` (when the hook returns);
        /// dropped for a player whose game doesn't run it (`has_client_code`).
        pub fn send_to_client(&self, channel: &str, data: &[u8]) {
            self.0.send_to_client(channel, data);
        }
        /// Whether the mod's client code runs in this player's game: they have Weld Client and it hasn't been
        /// switched off. Without it the mod still works, without its client extras.
        #[must_use]
        pub fn has_client_code(&self) -> bool {
            self.0.has_client_code()
        }
        player!();
        /// The player's HUD: the mod's elements (`Registrar::hud`).
        #[must_use]
        pub fn hud(&self) -> super::hud::Hud<'_> {
            super::hud::Hud(self.0)
        }
        /// The block that was broken.
        #[must_use]
        pub fn state(&self) -> State {
            State::from(self.0.state())
        }
        /// What's in the player's main hand.
        #[must_use]
        pub fn tool(&self) -> Held {
            Held(self.0.tool())
        }
        /// Sends the player a chat message.
        pub fn tell_player(&self, message: &str) {
            self.0.tell_player(message);
        }
        /// The world, to change it (applied when the handler returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
    }

    /// What `on_block_placed` handlers get: a block a player placed.
    pub struct PlacedEvent<'a>(&'a host::PlacedEvent);
    impl PlacedEvent<'_> {
        /// The player as an entity, to read and change: `ev.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
        #[must_use]
        pub fn player(&self) -> crate::events_ii::EntityView {
            crate::events_ii::EntityView::player(self.player_id())
        }
        /// Breaks a block as the player at their next tick, with their tool, drops, events and protection;
        /// checked again then (the same block, the same item in hand). At most 64 wait per player.
        pub fn break_block_as_player(&self, at: Pos) {
            self.0.break_block_as_player(super::hooks::host_pos(at));
        }
        /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
        pub fn play_sound(&self, sound: impl AsRef<str>) {
            super::host_hooks::play_sound_to(&self.player_id(), sound.as_ref());
        }
        /// Sends `data` to the mod's client part in this player's game, on `channel` (when the hook returns);
        /// dropped for a player whose game doesn't run it (`has_client_code`).
        pub fn send_to_client(&self, channel: &str, data: &[u8]) {
            self.0.send_to_client(channel, data);
        }
        /// Whether the mod's client code runs in this player's game: they have Weld Client and it hasn't been
        /// switched off. Without it the mod still works, without its client extras.
        #[must_use]
        pub fn has_client_code(&self) -> bool {
            self.0.has_client_code()
        }
        player!();
        /// The player's HUD: the mod's elements (`Registrar::hud`).
        #[must_use]
        pub fn hud(&self) -> super::hud::Hud<'_> {
            super::hud::Hud(self.0)
        }
        /// The block as placed.
        #[must_use]
        pub fn state(&self) -> State {
            State::from(self.0.state())
        }
        /// Sends the player a chat message.
        pub fn tell_player(&self, message: &str) {
            self.0.tell_player(message);
        }
        /// The world, to change it (applied when the handler returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
    }

    /// What `on_player_joined` handlers get: a player who is now fully in the world.
    pub struct JoinedEvent<'a>(&'a host::JoinedEvent);
    impl JoinedEvent<'_> {
        /// The player as an entity, to read and change: `ev.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
        #[must_use]
        pub fn player(&self) -> crate::events_ii::EntityView {
            crate::events_ii::EntityView::player(self.player_id())
        }
        /// Breaks a block as the player at their next tick, with their tool, drops, events and protection;
        /// checked again then (the same block, the same item in hand). At most 64 wait per player.
        pub fn break_block_as_player(&self, at: Pos) {
            self.0.break_block_as_player(super::hooks::host_pos(at));
        }
        /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
        pub fn play_sound(&self, sound: impl AsRef<str>) {
            super::host_hooks::play_sound_to(&self.player_id(), sound.as_ref());
        }
        /// Sends `data` to the mod's client part in this player's game, on `channel` (when the hook returns);
        /// dropped for a player whose game doesn't run it (`has_client_code`).
        pub fn send_to_client(&self, channel: &str, data: &[u8]) {
            self.0.send_to_client(channel, data);
        }
        /// Whether the mod's client code runs in this player's game: they have Weld Client and it hasn't been
        /// switched off. Without it the mod still works, without its client extras.
        #[must_use]
        pub fn has_client_code(&self) -> bool {
            self.0.has_client_code()
        }
        player!();
        /// The player's HUD: the mod's elements (`Registrar::hud`).
        #[must_use]
        pub fn hud(&self) -> super::hud::Hud<'_> {
            super::hud::Hud(self.0)
        }
        /// Sends the player a chat message.
        pub fn tell_player(&self, message: &str) {
            self.0.tell_player(message);
        }
        /// Gives the player `count` of an item; what doesn't fit drops at their feet.
        pub fn give(&self, item: &str, count: i32) {
            self.0.give(item, count);
        }
        /// The player's world, to change it (applied when the handler returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
    }

    /// What `on_player_left` handlers get: a player leaving (only world changes count).
    pub struct LeftEvent<'a>(&'a host::LeftEvent);
    impl LeftEvent<'_> {
        player!();
        /// The player's world, to change it (applied when the handler returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
    }

    /// One stack of a roll's items, as a handler sees it.
    #[derive(Debug, Clone)]
    pub struct LootItem {
        item: String,
        count: i32,
    }
    impl LootItem {
        /// The item's key, as "minecraft:diamond".
        #[must_use]
        pub fn item(&self) -> String {
            self.item.clone()
        }
        /// Whether it's this item.
        #[must_use]
        pub fn is(&self, item: &str) -> bool {
            self.item == item
        }
        /// How many.
        #[must_use]
        pub const fn count(&self) -> i32 {
            self.count
        }
    }

    /// What `on_loot` handlers get: a loot roll's table and its items, which they may change. Stacks they don't
    /// touch come back exactly as they were (enchantments and all).
    pub struct LootEvent<'a>(&'a host::LootEvent);
    impl LootEvent<'_> {
        /// The table's id, as "minecraft:chests/simple_dungeon".
        #[must_use]
        pub fn table(&self) -> String {
            self.0.table()
        }
        /// What the table is for, from its id's folder: "blocks", "chests", "entities", "gameplay"...
        #[must_use]
        pub fn kind(&self) -> String {
            let table = self.0.table();
            let path = table.split_once(':').map_or(table.as_str(), |(_, p)| p);
            path.split('/').next().unwrap_or("").to_owned()
        }
        /// The items, in order.
        #[must_use]
        pub fn items(&self) -> Vec<LootItem> {
            self.0.items().into_iter().map(|(item, count)| LootItem { item, count }).collect()
        }
        /// Whether any stack is this item.
        #[must_use]
        pub fn has(&self, item: &str) -> bool {
            self.0.items().iter().any(|(i, _)| i == item)
        }
        /// Adds `count` of an item.
        pub fn add(&self, item: &str, count: i32) {
            self.0.add(item, count);
        }
        /// Removes every stack of an item.
        pub fn remove(&self, item: &str) {
            self.0.remove(item);
        }
        /// Sets the count of every stack of an item (0 removes them).
        pub fn set_count(&self, item: &str, count: i32) {
            self.0.set_count(item, count);
        }
        /// Removes every item.
        pub fn clear(&self) {
            self.0.clear();
        }
        /// True with probability `p` (0 to 1).
        #[must_use]
        pub fn chance(&self, p: f32) -> bool {
            self.0.chance(p)
        }
        /// A whole number from `min` to `max`, both included.
        #[must_use]
        pub fn between(&self, min: i32, max: i32) -> i32 {
            self.0.between(min, max)
        }
        /// The tool's fortune level (0 without one).
        #[must_use]
        pub fn fortune(&self) -> i32 {
            self.0.fortune()
        }
    }

    type BreakHandler = Box<dyn Fn(&BreakEvent<'_>) -> Verdict + Send + Sync>;
    type BrokenHandler = Box<dyn Fn(&BrokenEvent<'_>) + Send + Sync>;
    type PlacedHandler = Box<dyn Fn(&PlacedEvent<'_>) + Send + Sync>;
    type JoinedHandler = Box<dyn Fn(&JoinedEvent<'_>) + Send + Sync>;
    type LeftHandler = Box<dyn Fn(&LeftEvent<'_>) + Send + Sync>;
    type LootHandler = Box<dyn Fn(&LootEvent<'_>) + Send + Sync>;

    thread_local! {
        static BREAK: RefCell<Vec<BreakHandler>> = const { RefCell::new(Vec::new()) };
        static BROKEN: RefCell<Vec<BrokenHandler>> = const { RefCell::new(Vec::new()) };
        static PLACED: RefCell<Vec<PlacedHandler>> = const { RefCell::new(Vec::new()) };
        static JOINED: RefCell<Vec<JoinedHandler>> = const { RefCell::new(Vec::new()) };
        static LEFT: RefCell<Vec<LeftHandler>> = const { RefCell::new(Vec::new()) };
        static LOOT: RefCell<Vec<LootHandler>> = const { RefCell::new(Vec::new()) };
    }

    fn add<H>(list: &'static std::thread::LocalKey<RefCell<Vec<H>>>, handler: H) -> u32 {
        list.with_borrow_mut(|v| {
            v.push(handler);
            u32::try_from(v.len() - 1).expect("fewer than 4 billion handlers")
        })
    }

    fn run<H, R>(list: &'static std::thread::LocalKey<RefCell<Vec<H>>>, n: u32, what: &str, f: impl FnOnce(&H) -> R) -> R {
        let ran = list.with_borrow(|v| v.get(n as usize).map(f));
        ran.unwrap_or_else(|| panic!("the server asked for {what} handler {n}, which this mod never registered"))
    }

    pub(super) fn add_break(h: BreakHandler) -> u32 {
        add(&BREAK, h)
    }
    pub(super) fn add_broken(h: BrokenHandler) -> u32 {
        add(&BROKEN, h)
    }
    pub(super) fn add_placed(h: PlacedHandler) -> u32 {
        add(&PLACED, h)
    }
    pub(super) fn add_joined(h: JoinedHandler) -> u32 {
        add(&JOINED, h)
    }
    pub(super) fn add_left(h: LeftHandler) -> u32 {
        add(&LEFT, h)
    }
    pub(super) fn add_loot(h: LootHandler) -> u32 {
        add(&LOOT, h)
    }

    #[doc(hidden)]
    pub fn __call_block_break(n: u32, ev: &host::BreakEvent) -> host::Verdict {
        match run(&BREAK, n, "block break", |h| h(&BreakEvent(ev))) {
            Verdict::Allow => host::Verdict::Allow,
            Verdict::Cancel => host::Verdict::Cancel,
        }
    }
    #[doc(hidden)]
    pub fn __call_block_broken(n: u32, ev: &host::BrokenEvent) {
        run(&BROKEN, n, "block broken", |h| h(&BrokenEvent(ev)));
    }
    #[doc(hidden)]
    pub fn __call_block_placed(n: u32, ev: &host::PlacedEvent) {
        run(&PLACED, n, "block placed", |h| h(&PlacedEvent(ev)));
    }
    #[doc(hidden)]
    pub fn __call_player_joined(n: u32, ev: &host::JoinedEvent) {
        run(&JOINED, n, "player joined", |h| h(&JoinedEvent(ev)));
    }
    #[doc(hidden)]
    pub fn __call_loot(n: u32, ev: &host::LootEvent) {
        run(&LOOT, n, "loot", |h| h(&LootEvent(ev)));
    }
    #[doc(hidden)]
    pub fn __call_player_left(n: u32, ev: &host::LeftEvent) {
        run(&LEFT, n, "player left", |h| h(&LeftEvent(ev)));
    }
}

/// Step 9b's events (Weld's api.md 9b): damage and death of any living entity, and the server's tick, start
/// and stop. The same names and methods as woven mods' `events_ii`.
pub mod events_ii {
    use std::cell::RefCell;

    use super::attributes::Change;
    use super::events::Verdict;
    use super::hooks::{Face, Hand, Held, Pos, State, World, pos};
    use super::host_hooks as host;
    use super::mobs::Order;

    const fn host_hand(hand: Hand) -> host::Hand {
        match hand {
            Hand::Main => host::Hand::Main,
            Hand::Off => host::Hand::Off,
        }
    }

    /// An effect an entity has: its level (from 1) and the ticks left (below 0: for good).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct EffectLeft {
        pub level: u32,
        pub ticks: i32,
    }

    /// An entity (a copy of what it was; what's asked of it goes to the entity itself).
    #[derive(Debug, Clone)]
    pub struct EntityView(pub(crate) host::EntityInfo);

    impl EntityView {
        /// Its type, `"minecraft:zombie"`; `"minecraft:player"` for players.
        #[must_use]
        pub fn kind(&self) -> String {
            self.0.kind.clone()
        }
        /// Its id (a UUID); a player's is their profile id.
        #[must_use]
        pub fn uuid(&self) -> String {
            self.0.uuid.clone()
        }
        /// Where it stands (the block its feet are in).
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos)
        }
        /// Its health, for a living entity.
        #[must_use]
        pub fn health(&self) -> Option<f32> {
            self.0.health
        }
        /// What it holds in its main hand, `"minecraft:diamond_sword"`; `"minecraft:air"` for nothing.
        #[must_use]
        pub fn main_hand(&self) -> String {
            self.0.main_hand.clone()
        }
        /// What it holds in its off hand.
        #[must_use]
        pub fn off_hand(&self) -> String {
            self.0.off_hand.clone()
        }
        /// The item in a hand, to read or change its values (`Registrar::item_data`) or look at its enchantments. `None` when it can't be
        /// known: the entity is gone, or its inventory is in use just then.
        #[must_use]
        pub fn held(&self, hand: Hand) -> Option<super::hooks::Held> {
            host::entity_held(&self.0.uuid, host_hand(hand)).map(super::hooks::Held)
        }
        /// Whether a player wears this item in an extra slot; false for anyone else.
        #[must_use]
        pub fn wears(&self, item: impl AsRef<str>) -> bool {
            self.worn_all().iter().any(|w| w.item.is(item.as_ref()))
        }
        /// What a player wears in the slots of a name: `worn("ring")`, `worn("example_gems:socket")`. Empty ones are left out.
        #[must_use]
        pub fn worn(&self, slot: &str) -> Vec<crate::worn::Worn> {
            self.wearing(Some(slot))
        }
        /// All a player wears in extra slots.
        #[must_use]
        pub fn worn_all(&self) -> Vec<crate::worn::Worn> {
            self.wearing(None)
        }
        fn wearing(&self, slot: Option<&str>) -> Vec<crate::worn::Worn> {
            let worn = host::entity_worn(&self.0.uuid, slot).into_iter();
            worn.map(|(slot, number, item)| crate::worn::Worn { slot, number, item: super::hooks::Held(item) }).collect()
        }
        /// Has a player put one of what's in a hand on, in the first free slot of this name it goes in, when the hook returns. Nothing happens
        /// when there's none, or for anyone else.
        pub fn wear_held(&self, hand: Hand, slot: &str) {
            self.ask(&host::EntityChange::WearHeld((host_hand(hand), slot.to_owned())));
        }
        /// Has a player wear a new item, when the hook returns: `ev.player().wear_new("ring", Item::new("gems:ruby_ring"))`. Without a free slot
        /// it goes into their inventory, or drops at their feet.
        pub fn wear_new(&self, slot: &str, item: crate::Item) {
            self.ask(&host::EntityChange::WearNew((slot.to_owned(), item.0)));
        }
        /// Takes what's in the `n`th slot of this name (from 0) off a player, when the hook returns, cursed or not: into their inventory, or at
        /// their feet.
        pub fn take_off(&self, slot: &str, n: u32) {
            self.ask(&host::EntityChange::TakeOff((slot.to_owned(), n, false)));
        }
        /// The same, but it's gone.
        pub fn remove_worn(&self, slot: &str, n: u32) {
            self.ask(&host::EntityChange::TakeOff((slot.to_owned(), n, true)));
        }
        /// Gives a player an item, with its values, when the hook returns: `ev.player().give(Item::new("gems:wand").with(&charge, 100))`.
        /// What doesn't fit drops at their feet. Nothing for anyone else.
        pub fn give(&self, item: crate::Item) {
            self.ask(&host::EntityChange::Give(item.0));
        }
        /// Wears the item in a hand by `n` uses, when the hook returns, as using it does: Unbreaking spares some, it breaks at the end,
        /// and not in Creative.
        pub fn wear_out(&self, hand: Hand, n: i32) {
            self.ask(&host::EntityChange::WearOut((host_hand(hand), n)));
        }
        /// Whether it's a player.
        #[must_use]
        pub fn is_player(&self) -> bool {
            self.0.player_name.is_some()
        }
        /// The player's name, for a player.
        #[must_use]
        pub fn player_name(&self) -> Option<String> {
            self.0.player_name.clone()
        }
        /// The player with this id (`ctx.player()`).
        pub(crate) fn player(id: String) -> Self {
            let gone = |id| host::EntityInfo {
                kind: "minecraft:player".to_owned(),
                uuid: id,
                pos: super::hooks::host_pos(Pos { x: 0, y: 0, z: 0 }),
                health: None,
                player_name: Some(String::new()),
                main_hand: "minecraft:air".to_owned(),
                off_hand: "minecraft:air".to_owned(),
            };
            Self(host::find_entity(&id).unwrap_or_else(|| gone(id)))
        }
        /// Sends a player a chat message; nothing for anyone else.
        pub fn tell(&self, message: &str) {
            host::message_to(&self.0.uuid, message, false);
        }
        /// Shows a player a line above their hotbar, for a moment (again and again to keep it there); nothing for anyone else.
        pub fn show_above_hotbar(&self, message: &str) {
            host::message_to(&self.0.uuid, message, true);
        }
        pub(crate) fn ask(&self, what: &host::EntityChange) {
            host::change_entity(&self.0.uuid, what);
        }
        /// The value of an attribute, the mod's own (`Registrar::attribute`) or a name such as `"minecraft:max_health"`, with
        /// everything that changes it. `None` for an entity that doesn't have it.
        #[must_use]
        pub fn attribute(&self, attribute: impl AsRef<str>) -> Option<f64> {
            host::entity_attribute(&self.0.uuid, attribute.as_ref())
        }
        /// The level of an enchantment on what it wears or holds, in the slots the enchantment is for: `"minecraft:looting"`;
        /// the highest when several have it, 0 for none.
        #[must_use]
        pub fn enchantment(&self, name: &str) -> u32 {
            host::entity_enchantment(&self.0.uuid, name)
        }
        /// An effect it has now, `"minecraft:speed"`.
        #[must_use]
        pub fn effect(&self, effect: impl AsRef<str>) -> Option<EffectLeft> {
            host::entity_effect(&self.0.uuid, effect.as_ref()).map(|(level, ticks)| EffectLeft { level, ticks })
        }
        /// Gives it an effect for `ticks` (20 a second; -1 for good) at `level`, 1 and up, when the hook returns.
        pub fn give_effect(&self, effect: impl AsRef<str>, ticks: i32, level: u32) {
            self.ask(&host::EntityChange::GiveEffect((effect.as_ref().to_owned(), ticks, level)));
        }
        /// Ends an effect, when the hook returns.
        pub fn end_effect(&self, effect: impl AsRef<str>) {
            self.ask(&host::EntityChange::EndEffect(effect.as_ref().to_owned()));
        }
        /// Heals it, when the hook returns: 2.0 is one heart. The dead stay dead.
        pub fn heal(&self, amount: f32) {
            self.ask(&host::EntityChange::Heal(amount));
        }
        /// Whether it's a young one.
        #[must_use]
        pub fn is_baby(&self) -> bool {
            host::entity_is_baby(&self.0.uuid)
        }
        /// Makes an animal a young one, which grows up in 20 minutes, or a grown one, when the hook returns. Nothing for what has no young.
        pub fn set_baby(&self, baby: bool) {
            self.ask(&host::EntityChange::Young(baby));
        }
        /// Plays one of a mod's mob's own animations, by its name in the mob's file, for who sees it; again starts it over. One that
        /// loops plays until `stop_playing`. "idle", "walk" and "death" play by themselves.
        pub fn play(&self, animation: &str) {
            self.ask(&host::EntityChange::Play((animation.to_owned(), true)));
        }
        /// Ends an animation `play` started.
        pub fn stop_playing(&self, animation: &str) {
            self.ask(&host::EntityChange::Play((animation.to_owned(), false)));
        }
        /// Sends one of the mods' mobs somewhere, when the hook returns, at `speed` times its own; `.order()` says how it goes. A new one
        /// takes the old one's place. It needs `.orders()` in its goals, and goes at most half a minute.
        pub fn walk_to(&self, pos: Pos, speed: f64) {
            self.ask(&host::EntityChange::WalkTo((super::hooks::host_pos(pos), speed)));
        }
        /// Sits a player down on a block, when the hook returns: `ctx.player().sit(ctx.pos(), 0.5)` in a chair's `on_used`, with how high
        /// the seat is above the block's floor. On a block with `.faces_player()` they look out of its front. Sneaking gets off, beside it,
        /// and so does taking the block away. One player to a block; nothing happens for who sneaks, or is more than 16 blocks away.
        pub fn sit(&self, pos: Pos, height: f64) {
            self.ask(&host::EntityChange::Sit((super::hooks::host_pos(pos), height)));
        }
        /// Lays a player down on one of the mods' blocks, when the hook returns, by the rules of a bed: only when it's dark, not with
        /// monsters near, not in the Nether; why not is said above their hotbar. The night passes as with beds. It doesn't change where
        /// they come back after death: `set_respawn` does.
        pub fn sleep(&self, pos: Pos) {
            self.ask(&host::EntityChange::Sleep(super::hooks::host_pos(pos)));
        }
        /// Has it throw one of an item that's thrown (`ItemBuilder::throws`), where it looks, when the hook returns. None is taken from it.
        pub fn throw(&self, item: super::Item) {
            self.ask(&host::EntityChange::Throw((item.0, None)));
        }
        /// The same, at somebody, aimed a little higher the farther they are: a mob's shot.
        pub fn throw_at(&self, item: super::Item, at: &Self) {
            self.ask(&host::EntityChange::Throw((item.0, Some(at.0.uuid.clone()))));
        }
        /// Has it ride another entity, when the hook returns: a player on a mob, a mob on a mob. The other needs room: one place, or as many
        /// as a mod's mob has seats (`.seat(..)`). Only a mod's `.rideable(..)` mob is steered.
        pub fn ride(&self, on: &Self) {
            self.ask(&host::EntityChange::Ride(on.0.uuid.clone()));
        }
        /// Gives a player an item, into the first bags they carry or wear that take it (`ItemBuilder::keeps`), else as `give`: a magnet, a
        /// miner's pouch.
        pub fn stow(&self, item: super::Item) {
            self.ask(&host::EntityChange::Stow(item.0));
        }
        /// Opens the bag a player has in a hand, when the hook returns, as a right-click does.
        pub fn open_held(&self, hand: Hand) {
            self.ask(&host::EntityChange::OpenHeld(host_hand(hand)));
        }
        /// Opens the bag a player wears in an extra slot, by the slot's name: `player.open_worn("back")` from a key.
        pub fn open_worn(&self, slot: &str) {
            self.ask(&host::EntityChange::OpenWorn(slot.to_owned()));
        }
        /// What it rides, a boat and a mob alike; not a block's seat (`sitting_on`).
        #[must_use]
        pub fn riding(&self) -> Option<Self> {
            host::entity_rides(&self.0.uuid).map(Self)
        }
        /// Who rides it, the one in the first seat first.
        #[must_use]
        pub fn riders(&self) -> Vec<Self> {
            host::entity_riders(&self.0.uuid).into_iter().map(Self).collect()
        }
        /// Gets it up from where it sits or sleeps, or off what it rides, when the hook returns.
        pub fn stand_up(&self) {
            self.ask(&host::EntityChange::StandUp);
        }
        /// Has a player come back here after death, when the hook returns, whatever is there then, and tells them so.
        pub fn set_respawn(&self, pos: Pos) {
            self.ask(&host::EntityChange::Respawn(super::hooks::host_pos(pos)));
        }
        /// The block a player sits on, by `sit`.
        #[must_use]
        pub fn sitting_on(&self) -> Option<Pos> {
            host::entity_sits_on(&self.0.uuid).map(super::hooks::pos)
        }
        /// Whether it sleeps.
        #[must_use]
        pub fn is_sleeping(&self) -> bool {
            host::entity_sleeps(&self.0.uuid)
        }
        /// Sends it to a place in a dimension, a mod's (`Registrar::dimension`) or `"minecraft:the_nether"`, when the hook returns and the land
        /// there is made: a player sees "loading" for a moment, any other entity goes with what it carries. It stands on the block's floor, in
        /// whatever is there. Not between domains.
        pub fn send(&self, dimension: impl AsRef<str>, pos: Pos) {
            self.ask(&host::EntityChange::Send((dimension.as_ref().to_owned(), super::hooks::host_pos(pos))));
        }
        /// The same to the highest free ground at `x`, `z`, or up to 16 blocks beside it; where there's none, on a small platform of stone.
        pub fn send_to_ground(&self, dimension: impl AsRef<str>, x: i32, z: i32) {
            self.ask(&host::EntityChange::SendToGround((dimension.as_ref().to_owned(), x, z)));
        }
        /// How its last `walk_to` goes; `None` without one, or after `stop`.
        #[must_use]
        pub fn order(&self) -> Option<Order> {
            host::entity_order(&self.0.uuid).map(|o| match o {
                host::MobOrder::Waiting => Order::Waiting,
                host::MobOrder::Walking => Order::Walking,
                host::MobOrder::Arrived => Order::Arrived,
                host::MobOrder::NoWay => Order::NoWay,
                host::MobOrder::TookTooLong => Order::TookTooLong,
            })
        }
        /// Has one of the mods' mobs look at an entity, by its id, for two seconds, while it walks too: `ctx.me().look_at(&ctx.player().uuid())`.
        pub fn look_at(&self, id: &str) {
            self.ask(&host::EntityChange::LookAt(id.to_owned()));
        }
        /// Has it look at a block for two seconds.
        pub fn look_at_pos(&self, pos: Pos) {
            self.ask(&host::EntityChange::LookAtPos(super::hooks::host_pos(pos)));
        }
        /// Sends one of the mods' mobs against an entity, by its id, before whom it goes for by itself: until that one is dead or farther than
        /// its `.follow_range`, or `stop`. It needs `melee` in its goals. Not against a player in Creative.
        pub fn attack(&self, id: &str) {
            self.ask(&host::EntityChange::Attack(id.to_owned()));
        }
        /// Ends what `walk_to`, `look_at` and `attack` said. What it does by itself goes on.
        pub fn stop(&self) {
            self.ask(&host::EntityChange::Stop);
        }
        /// Whom a mob fights now, by itself or as `attack` said.
        #[must_use]
        pub fn target(&self) -> Option<Self> {
            host::entity_target(&self.0.uuid).map(Self)
        }
        /// Hurts it, when the hook returns, with armor and other mods' say as any damage: `hurt("minecraft:magic", 4.0)`.
        pub fn hurt(&self, damage_type: &str, amount: f32) {
            self.ask(&host::EntityChange::Hurt((damage_type.to_owned(), amount, None)));
        }
        /// Hurts it in the name of another entity, by its id: `hurt_by(&ctx.player_id(), "minecraft:player_attack", 4.0)`.
        pub fn hurt_by(&self, by: &str, damage_type: &str, amount: f32) {
            self.ask(&host::EntityChange::Hurt((damage_type.to_owned(), amount, Some(by.to_owned()))));
        }
        /// Changes an attribute, when the hook returns, under a name of the mod's own: the same name again replaces it.
        /// `change("minecraft:max_health", "hearts", Change::Add, 4.0)` is two more hearts. It stays, over restarts and
        /// death, until `unchange`, or until the mod goes.
        pub fn change(&self, attribute: impl AsRef<str>, name: &str, how: Change, amount: f64) {
            self.changed(attribute.as_ref(), name, how, amount, true);
        }
        /// The same, but only until the entity is loaded again (a player: until they leave or die).
        pub fn change_until_reload(&self, attribute: impl AsRef<str>, name: &str, how: Change, amount: f64) {
            self.changed(attribute.as_ref(), name, how, amount, false);
        }
        fn changed(&self, attribute: &str, name: &str, how: Change, amount: f64, lasting: bool) {
            let how = crate::attributes::how(how);
            self.ask(&host::EntityChange::Change((attribute.to_owned(), name.to_owned(), how, amount, lasting)));
        }
        /// Gives a player an advancement, all of it, at their next tick: `award("example_gems:first_ruby")`. Nothing for anyone
        /// else, or when they have it.
        pub fn award(&self, advancement: &str) {
            self.ask(&host::EntityChange::Advancement((advancement.to_owned(), None, true)));
        }
        /// Meets one condition of an advancement, by its name in the file.
        pub fn award_part(&self, advancement: &str, condition: &str) {
            self.ask(&host::EntityChange::Advancement((advancement.to_owned(), Some(condition.to_owned()), true)));
        }
        /// Takes an advancement away again, at their next tick. They can earn it once more.
        pub fn revoke(&self, advancement: &str) {
            self.ask(&host::EntityChange::Advancement((advancement.to_owned(), None, false)));
        }
        /// Whether a player has completed an advancement, as of their last tick.
        #[must_use]
        pub fn has_advancement(&self, advancement: &str) -> bool {
            host::has_advancement(&self.0.uuid, advancement)
        }
        /// Takes the mod's own change of this name off, when the hook returns.
        pub fn unchange(&self, attribute: impl AsRef<str>, name: &str) {
            self.ask(&host::EntityChange::Unchange((attribute.as_ref().to_owned(), name.to_owned())));
        }
    }

    /// What `on_entity_damage` handlers get: a living entity (players too) is about to be hurt.
    pub struct DamageEvent<'a>(&'a host::DamageEvent);
    impl DamageEvent<'_> {
        /// The entity being hurt.
        #[must_use]
        pub fn entity(&self) -> EntityView {
            EntityView(self.0.entity())
        }
        /// The damage type, `"minecraft:fall"`.
        #[must_use]
        pub fn damage_type(&self) -> String {
            self.0.damage_type()
        }
        /// The amount, as an earlier mod may have set it.
        #[must_use]
        pub fn amount(&self) -> f32 {
            self.0.amount()
        }
        /// Changes the amount; later mods see the new one. Negative or not-a-number becomes 0.
        pub fn set_amount(&self, amount: f32) {
            self.0.set_amount(amount);
        }
        /// The entity that caused it (the shooter, the attacker), if any.
        #[must_use]
        pub fn attacker(&self) -> Option<EntityView> {
            self.0.attacker().map(EntityView)
        }
        /// The entity that hit (the arrow), if any.
        #[must_use]
        pub fn direct(&self) -> Option<EntityView> {
            self.0.direct().map(EntityView)
        }
        /// Sends a player in the entity's world (by id) a chat message (when the handler returns).
        pub fn tell(&self, player_id: &str, message: &str) {
            self.0.tell(player_id, message);
        }
    }

    /// What `on_entity_damaged` (a hit landed) and `on_entity_death` (it died) handlers get.
    pub struct HurtEvent<'a>(&'a host::HurtEvent);
    /// What `on_entity_damaged` handlers get.
    pub type DamagedEvent<'a> = HurtEvent<'a>;
    /// What `on_entity_death` handlers get.
    pub type DeathEvent<'a> = HurtEvent<'a>;
    impl HurtEvent<'_> {
        /// The entity hurt, or that died.
        #[must_use]
        pub fn entity(&self) -> EntityView {
            EntityView(self.0.entity())
        }
        /// The damage type.
        #[must_use]
        pub fn damage_type(&self) -> String {
            self.0.damage_type()
        }
        /// The amount taken (for a death, the killing hit's).
        #[must_use]
        pub fn amount(&self) -> f32 {
            self.0.amount()
        }
        /// The entity that caused it (for a death, the killer), if any.
        #[must_use]
        pub fn attacker(&self) -> Option<EntityView> {
            self.0.attacker().map(EntityView)
        }
        /// The entity that hit (the arrow), if any.
        #[must_use]
        pub fn direct(&self) -> Option<EntityView> {
            self.0.direct().map(EntityView)
        }
        /// The entity's world, to change it (applied when the handler returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
        /// Sends a player in the entity's world (by id) a chat message (when the handler returns).
        pub fn tell(&self, player_id: &str, message: &str) {
            self.0.tell(player_id, message);
        }
    }

    /// A player online, as the server events see them.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct OnlinePlayer {
        pub name: String,
        /// A UUID.
        pub id: String,
        /// Their world, `"minecraft:overworld"`.
        pub dimension: String,
        pub pos: Pos,
    }

    /// What `on_server_tick`, `on_server_started` and `on_server_stopping` handlers get.
    pub struct ServerEvent<'a>(&'a host::ServerEvent);

    impl<'a> ServerEvent<'a> {
        pub(crate) const fn __new(ev: &'a host::ServerEvent) -> Self {
            Self(ev)
        }
    }
    impl ServerEvent<'_> {
        /// Ticks since the server started (the first is 1).
        #[must_use]
        pub fn tick(&self) -> u64 {
            self.0.tick()
        }
        /// A world by its dimension, to read and change it (applied when the handler returns).
        #[must_use]
        pub fn world(&self, dimension: &str) -> Option<World> {
            self.0.world(dimension).map(World)
        }
        /// The players online.
        #[must_use]
        pub fn players(&self) -> Vec<OnlinePlayer> {
            self.0.players().into_iter().map(|p| OnlinePlayer { name: p.name, id: p.id, dimension: p.dimension, pos: pos(p.pos) }).collect()
        }
        /// Sends a player (by id) a chat message (when the handler returns).
        pub fn tell(&self, player_id: &str, message: &str) {
            self.0.tell(player_id, message);
        }
    }

    /// A use handler's answer.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum UseVerdict {
        /// Not this mod's business: later mods are asked, then the game's own use runs.
        Pass,
        /// Stop the use; later mods aren't asked, and every mod's world changes, gifts and breaks are dropped.
        Cancel,
        /// The mod did it: later mods aren't asked and the game's own use doesn't run.
        Handled,
    }

    /// What `on_item_use`, `on_block_use` and `on_entity_use` handlers get: a player right-clicks with a hand.
    /// World changes, gifts and breaks wait until every mod answered and are dropped on a cancel; messages and
    /// HUD changes are sent anyway.
    pub struct UseEvent<'a>(&'a host::UseEvent);
    /// What `on_item_use` handlers get.
    pub type ItemUseEvent<'a> = UseEvent<'a>;
    /// What `on_block_use` handlers get.
    pub type BlockUseEvent<'a> = UseEvent<'a>;
    /// What `on_entity_use` handlers get.
    pub type EntityUseEvent<'a> = UseEvent<'a>;
    impl UseEvent<'_> {
        /// The player as an entity, to read and change: `ev.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
        #[must_use]
        pub fn player(&self) -> crate::events_ii::EntityView {
            crate::events_ii::EntityView::player(self.player_id())
        }
        /// The player's name.
        #[must_use]
        pub fn player_name(&self) -> String {
            self.0.player_name()
        }
        /// The player's id (a UUID).
        #[must_use]
        pub fn player_id(&self) -> String {
            self.0.player_id()
        }
        /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
        #[must_use]
        pub fn allowed(&self, permission: &crate::permissions::Permission) -> bool {
            permission.allows(&self.player_id())
        }
        /// Where the player is.
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// The hand used.
        #[must_use]
        pub fn hand(&self) -> Hand {
            match self.0.hand() {
                host::Hand::Main => Hand::Main,
                host::Hand::Off => Hand::Off,
            }
        }
        /// What that hand holds.
        #[must_use]
        pub fn held(&self) -> Held {
            Held(self.0.held())
        }
        /// The block clicked, for a block use.
        #[must_use]
        pub fn block(&self) -> Option<Pos> {
            self.0.block().map(pos)
        }
        /// The side of it clicked, for a block use.
        #[must_use]
        pub fn face(&self) -> Option<Face> {
            self.0.face().map(|f| match f {
                host::Face::Down => Face::Down,
                host::Face::Up => Face::Up,
                host::Face::North => Face::North,
                host::Face::South => Face::South,
                host::Face::West => Face::West,
                host::Face::East => Face::East,
            })
        }
        /// The block's state, for a block use.
        #[must_use]
        pub fn state(&self) -> Option<State> {
            self.0.state().map(State::from)
        }
        /// The entity clicked, for an entity use.
        #[must_use]
        pub fn entity(&self) -> Option<EntityView> {
            self.0.entity().map(EntityView)
        }
        /// Sends the player a chat message (also when the use is cancelled).
        pub fn tell_player(&self, message: &str) {
            self.0.tell_player(message);
        }
        /// The player's HUD: the mod's elements (`Registrar::hud`).
        #[must_use]
        pub fn hud(&self) -> super::hud::Hud<'_> {
            super::hud::Hud(self.0)
        }
        /// Gives the player `count` of an item, unless a mod cancels the use.
        pub fn give(&self, item: &str, count: i32) {
            self.0.give(item, count);
        }
        /// Opens one of the mod's screens for the player, in place of a block's own: answer `UseVerdict::Handled` after it. `false` when it
        /// can't: the player has no Weld Client, or the screen didn't register.
        pub fn open_menu(&self, menu: super::menus::ModMenu, title: &str) -> bool {
            self.0.open_menu(menu.0, title)
        }
        /// The player's world, to change it (applied unless a mod cancels the use).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
        /// Breaks a block as the player at their next tick (unless a mod cancels the use).
        pub fn break_block_as_player(&self, at: Pos) {
            self.0.break_block_as_player(super::hooks::host_pos(at));
        }
    }

    /// What `on_chat` handlers get: a chat line a player sent (signed: read only).
    pub struct ChatEvent<'a>(&'a host::ChatEvent);
    impl ChatEvent<'_> {
        /// The player's name.
        #[must_use]
        pub fn player_name(&self) -> String {
            self.0.player_name()
        }
        /// The player's id (a UUID).
        #[must_use]
        pub fn player_id(&self) -> String {
            self.0.player_id()
        }
        /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
        #[must_use]
        pub fn allowed(&self, permission: &crate::permissions::Permission) -> bool {
            permission.allows(&self.player_id())
        }
        /// Where the player is.
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// The line, as typed.
        #[must_use]
        pub fn message(&self) -> String {
            self.0.message()
        }
        /// Sends the player a chat message.
        pub fn tell_player(&self, message: &str) {
            self.0.tell_player(message);
        }
    }

    /// What `on_player_tick` and `on_player_respawned` handlers get.
    pub struct PlayerEvent<'a>(&'a host::PlayerEvent);
    /// What `on_player_tick` handlers get.
    pub type PlayerTickEvent<'a> = PlayerEvent<'a>;
    /// What `on_player_respawned` handlers get.
    pub type RespawnEvent<'a> = PlayerEvent<'a>;
    impl PlayerEvent<'_> {
        /// The player as an entity, to read and change: `ev.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
        #[must_use]
        pub fn player(&self) -> crate::events_ii::EntityView {
            crate::events_ii::EntityView::player(self.player_id())
        }
        /// The player's name.
        #[must_use]
        pub fn player_name(&self) -> String {
            self.0.player_name()
        }
        /// The player's id (a UUID).
        #[must_use]
        pub fn player_id(&self) -> String {
            self.0.player_id()
        }
        /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
        #[must_use]
        pub fn allowed(&self, permission: &crate::permissions::Permission) -> bool {
            permission.allows(&self.player_id())
        }
        /// Where the player is.
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// For a respawn: after dying (`false` when leaving the End, and on a tick).
        #[must_use]
        pub fn after_death(&self) -> bool {
            self.0.after_death()
        }
        /// Sends the player a chat message.
        pub fn tell_player(&self, message: &str) {
            self.0.tell_player(message);
        }
        /// The player's HUD: the mod's elements (`Registrar::hud`).
        #[must_use]
        pub fn hud(&self) -> super::hud::Hud<'_> {
            super::hud::Hud(self.0)
        }
        /// Gives the player `count` of an item; what doesn't fit drops at their feet.
        pub fn give(&self, item: &str, count: i32) {
            self.0.give(item, count);
        }
        /// The player's world, to change it (applied when the handler returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
        /// Breaks a block as the player at their next tick.
        pub fn break_block_as_player(&self, at: Pos) {
            self.0.break_block_as_player(super::hooks::host_pos(at));
        }
        /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
        pub fn play_sound(&self, sound: impl AsRef<str>) {
            super::host_hooks::play_sound_to(&self.player_id(), sound.as_ref());
        }
        /// Sends `data` to the mod's client part in this player's game, on `channel` (when the handler returns).
        pub fn send_to_client(&self, channel: &str, data: &[u8]) {
            self.0.send_to_client(channel, data);
        }
        /// Whether the mod's client code runs in this player's game.
        #[must_use]
        pub fn has_client_code(&self) -> bool {
            self.0.has_client_code()
        }
    }

    /// What `on_advancement` handlers get: a player has just completed an advancement, any mod's or vanilla's. Everything of
    /// `PlayerEvent` works too (`ev.player()`, `ev.tell_player(..)`, `ev.give(..)`).
    pub struct AdvancementEvent<'a> {
        on: PlayerEvent<'a>,
        name: String,
    }
    impl AdvancementEvent<'_> {
        /// The advancement, `"example_gems:first_ruby"`.
        #[must_use]
        pub fn name(&self) -> &str {
            &self.name
        }
    }
    impl<'a> std::ops::Deref for AdvancementEvent<'a> {
        type Target = PlayerEvent<'a>;
        fn deref(&self) -> &PlayerEvent<'a> {
            &self.on
        }
    }

    /// What `on_dimension_changed` handlers get: a player has come into another dimension, by a portal, a command or a mod. Everything of
    /// `PlayerEvent` works too (`ev.player()`, `ev.pos()`, `ev.tell_player(..)`).
    pub struct DimensionEvent<'a> {
        on: PlayerEvent<'a>,
        from: String,
        to: String,
    }
    impl DimensionEvent<'_> {
        /// Where they were, `"minecraft:overworld"` or a mod's, `"example_gems:ruby_depths"`.
        #[must_use]
        pub fn from(&self) -> &str {
            &self.from
        }
        /// Where they are now.
        #[must_use]
        pub fn to(&self) -> &str {
            &self.to
        }
    }
    impl<'a> std::ops::Deref for DimensionEvent<'a> {
        type Target = PlayerEvent<'a>;
        fn deref(&self) -> &PlayerEvent<'a> {
            &self.on
        }
    }

    type DimensionHandler = Box<dyn Fn(&DimensionEvent<'_>) + Send + Sync>;
    type AdvancementHandler = Box<dyn Fn(&AdvancementEvent<'_>) + Send + Sync>;
    type UseHandler = Box<dyn Fn(&UseEvent<'_>) -> UseVerdict + Send + Sync>;
    type ChatHandler = Box<dyn Fn(&ChatEvent<'_>) -> Verdict + Send + Sync>;
    type PlayerHandler = Box<dyn Fn(&PlayerEvent<'_>) + Send + Sync>;
    type DamageHandler = Box<dyn Fn(&DamageEvent<'_>) -> Verdict + Send + Sync>;
    type HurtHandler = Box<dyn Fn(&HurtEvent<'_>) + Send + Sync>;
    type ServerHandler = Box<dyn Fn(&ServerEvent<'_>) + Send + Sync>;

    thread_local! {
        static DAMAGE: RefCell<Vec<DamageHandler>> = const { RefCell::new(Vec::new()) };
        static DAMAGED: RefCell<Vec<HurtHandler>> = const { RefCell::new(Vec::new()) };
        static DEATH: RefCell<Vec<HurtHandler>> = const { RefCell::new(Vec::new()) };
        static TICK: RefCell<Vec<ServerHandler>> = const { RefCell::new(Vec::new()) };
        static STARTED: RefCell<Vec<ServerHandler>> = const { RefCell::new(Vec::new()) };
        static STOPPING: RefCell<Vec<ServerHandler>> = const { RefCell::new(Vec::new()) };
        /// Item, block and entity use: one list (the server calls `call-use` with the number).
        static USE: RefCell<Vec<UseHandler>> = const { RefCell::new(Vec::new()) };
        static CHAT: RefCell<Vec<ChatHandler>> = const { RefCell::new(Vec::new()) };
        static PLAYER_TICK: RefCell<Vec<PlayerHandler>> = const { RefCell::new(Vec::new()) };
        static RESPAWNED: RefCell<Vec<PlayerHandler>> = const { RefCell::new(Vec::new()) };
        static ADVANCEMENT: RefCell<Vec<AdvancementHandler>> = const { RefCell::new(Vec::new()) };
        static DIMENSION: RefCell<Vec<DimensionHandler>> = const { RefCell::new(Vec::new()) };
    }

    fn add<H>(list: &'static std::thread::LocalKey<RefCell<Vec<H>>>, handler: H) -> u32 {
        list.with_borrow_mut(|v| {
            v.push(handler);
            u32::try_from(v.len() - 1).expect("fewer than 4 billion handlers")
        })
    }

    fn run<H, R>(list: &'static std::thread::LocalKey<RefCell<Vec<H>>>, n: u32, what: &str, f: impl FnOnce(&H) -> R) -> R {
        let ran = list.with_borrow(|v| v.get(n as usize).map(f));
        ran.unwrap_or_else(|| panic!("the server asked for {what} handler {n}, which this mod never registered"))
    }

    pub(super) fn add_damage(h: DamageHandler) -> u32 {
        add(&DAMAGE, h)
    }
    pub(super) fn add_damaged(h: HurtHandler) -> u32 {
        add(&DAMAGED, h)
    }
    pub(super) fn add_death(h: HurtHandler) -> u32 {
        add(&DEATH, h)
    }
    pub(super) fn add_use(h: UseHandler) -> u32 {
        add(&USE, h)
    }
    pub(super) fn add_chat(h: ChatHandler) -> u32 {
        add(&CHAT, h)
    }
    pub(super) fn add_player(respawn: bool, h: PlayerHandler) -> u32 {
        if respawn { add(&RESPAWNED, h) } else { add(&PLAYER_TICK, h) }
    }
    pub(super) fn add_dimension(h: DimensionHandler) -> u32 {
        add(&DIMENSION, h)
    }
    #[doc(hidden)]
    pub fn __call_dimension(n: u32, ev: &host::PlayerEvent, from: String, to: String) {
        run(&DIMENSION, n, "dimension", |h| h(&DimensionEvent { on: PlayerEvent(ev), from, to }));
    }
    pub(super) fn add_advancement(h: AdvancementHandler) -> u32 {
        add(&ADVANCEMENT, h)
    }
    #[doc(hidden)]
    pub fn __call_advancement(n: u32, ev: &host::PlayerEvent, name: String) {
        run(&ADVANCEMENT, n, "advancement", |h| h(&AdvancementEvent { on: PlayerEvent(ev), name }));
    }
    #[doc(hidden)]
    pub fn __call_use(n: u32, ev: &host::UseEvent) -> host::UseVerdict {
        match run(&USE, n, "use", |h| h(&UseEvent(ev))) {
            UseVerdict::Pass => host::UseVerdict::Pass,
            UseVerdict::Cancel => host::UseVerdict::Cancel,
            UseVerdict::Handled => host::UseVerdict::Handled,
        }
    }
    #[doc(hidden)]
    pub fn __call_chat(n: u32, ev: &host::ChatEvent) -> host::Verdict {
        match run(&CHAT, n, "chat", |h| h(&ChatEvent(ev))) {
            Verdict::Allow => host::Verdict::Allow,
            Verdict::Cancel => host::Verdict::Cancel,
        }
    }
    #[doc(hidden)]
    pub fn __call_player(respawn: bool, n: u32, ev: &host::PlayerEvent) {
        let list = if respawn { &RESPAWNED } else { &PLAYER_TICK };
        run(list, n, "player event", |h| h(&PlayerEvent(ev)));
    }
    pub(super) fn add_server(which: u8, h: ServerHandler) -> u32 {
        match which {
            0 => add(&TICK, h),
            1 => add(&STARTED, h),
            _ => add(&STOPPING, h),
        }
    }

    #[doc(hidden)]
    pub fn __call_entity_damage(n: u32, ev: &host::DamageEvent) -> host::Verdict {
        match run(&DAMAGE, n, "entity damage", |h| h(&DamageEvent(ev))) {
            Verdict::Allow => host::Verdict::Allow,
            Verdict::Cancel => host::Verdict::Cancel,
        }
    }
    #[doc(hidden)]
    pub fn __call_entity_damaged(n: u32, ev: &host::HurtEvent) {
        run(&DAMAGED, n, "entity damaged", |h| h(&HurtEvent(ev)));
    }
    #[doc(hidden)]
    pub fn __call_entity_death(n: u32, ev: &host::HurtEvent) {
        run(&DEATH, n, "entity death", |h| h(&HurtEvent(ev)));
    }
    #[doc(hidden)]
    pub fn __call_server(which: u8, n: u32, ev: &host::ServerEvent) {
        let list = match which {
            0 => &TICK,
            1 => &STARTED,
            _ => &STOPPING,
        };
        run(list, n, "server event", |h| h(&ServerEvent(ev)));
    }
}

/// The names a mod uses (the conditions are in `loot`: `use weld_mod::loot::*;`).
/// Mod screens (Weld's client.md 8c): `reg.menu(..)` describes one, `UseContext::open_menu` opens it. The same
/// names and methods as woven mods'.
pub mod menus {
    use std::cell::RefCell;

    use super::bindings::weld::api::{hooks as host_hooks, registrar as host};
    use super::hooks::{Held, Pos, World};

    /// Which end of the target a shift-click fills first.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Fill {
        Forward,
        Backward,
    }

    /// A screen a mod registered.
    #[derive(Debug, Clone, Copy)]
    pub struct ModMenu(pub(crate) u32);

    type ButtonHook = Box<dyn Fn(&MenuContext<'_>, &str) + Send + Sync>;
    type TickHook = Box<dyn Fn(&MenuContext<'_>) + Send + Sync>;

    thread_local! {
        static BUTTON: RefCell<Vec<ButtonHook>> = const { RefCell::new(Vec::new()) };
        static TICK: RefCell<Vec<TickHook>> = const { RefCell::new(Vec::new()) };
    }

    /// A screen being built: positions are where items are drawn, as in vanilla's menus.
    pub struct MenuBuilder {
        pub(crate) inner: host::MenuBuilder,
    }

    impl MenuBuilder {
        /// Its size in pixels (176 by 166, vanilla's, until set).
        pub fn size(self, width: i32, height: i32) -> Self {
            self.inner.size(width, height);
            self
        }
        /// A texture drawn at the screen's corner, as "<mod>:textures/gui/polisher.png".
        pub fn background(self, texture: &str) -> Self {
            self.inner.background(texture);
            self
        }
        /// Where the title is drawn.
        pub fn title_at(self, x: i32, y: i32) -> Self {
            self.inner.title_at(x, y);
            self
        }
        /// A slot, its item drawn at `x`, `y`.
        pub fn slot(self, name: &str, x: i32, y: i32) -> Self {
            self.inner.slot(name, x, y);
            self
        }
        /// A grid of slots, `columns` by `rows`, its first item drawn at `x`, `y`: `.slots("items", 8, 18, 9, 3)` is a
        /// chest's. `accepts` and `take_only` after it, shift-clicks and the hooks' calls take the grid by its name, as
        /// one; a single slot of it is "items.0" to "items.26" in hooks.
        pub fn slots(self, name: &str, x: i32, y: i32, columns: i32, rows: i32) -> Self {
            self.inner.slots(name, x, y, columns, rows);
            self
        }
        /// The last slot takes only this item.
        pub fn accepts(self, item: &str) -> Self {
            self.inner.accepts(item);
            self
        }
        /// The last slot takes only items in this tag.
        pub fn accepts_tag(self, tag: &str) -> Self {
            self.inner.accepts_tag(tag);
            self
        }
        /// The last slot takes only what a recipe of this kind uses.
        pub fn accepts_recipe(self, kind: crate::recipe_kinds::ModRecipeKind) -> Self {
            self.accepts_tag(&kind.tag())
        }
        /// The last slot takes nothing from the player (an output).
        pub fn take_only(self) -> Self {
            self.inner.take_only();
            self
        }
        /// The player's inventory, its first item at `x`, `y` (vanilla's: 8, 84).
        pub fn player_inventory(self, x: i32, y: i32) -> Self {
            self.inner.player_inventory(x, y);
            self
        }
        /// Shift-clicking `from` (a slot, or "player") moves into `to`.
        pub fn shift_click(self, from: &str, to: &str, fill: Fill) -> Self {
            self.shift_click_any(from, &[to], fill)
        }
        /// Shift-clicking `from` moves into the first of `to` that takes anything.
        pub fn shift_click_any(self, from: &str, to: &[&str], fill: Fill) -> Self {
            let to: Vec<String> = to.iter().map(|s| (*s).to_owned()).collect();
            self.inner.shift_click(from, &to, fill == Fill::Backward);
            self
        }
        /// Shift-clicks between the inventory and the hotbar where no route says otherwise.
        pub fn inventory_hotbar_fallback(self) -> Self {
            self.inner.inventory_hotbar_fallback();
            self
        }
        /// A progress bar drawn with a sprite, as "minecraft:container/furnace/burn_progress".
        pub fn progress(self, name: &str, x: i32, y: i32, width: i32, height: i32, sprite: &str) -> Self {
            self.inner.progress(name, x, y, width, height, sprite);
            self
        }
        /// The last bar's full value (100 until set).
        pub fn max(self, max: i32) -> Self {
            self.inner.max(max);
            self
        }
        pub fn towards_right(self) -> Self {
            self.inner.towards(host::Towards::Right);
            self
        }
        pub fn towards_left(self) -> Self {
            self.inner.towards(host::Towards::Left);
            self
        }
        pub fn towards_up(self) -> Self {
            self.inner.towards(host::Towards::Up);
            self
        }
        pub fn towards_down(self) -> Self {
            self.inner.towards(host::Towards::Down);
            self
        }
        /// A button; a press runs `on_button` with its name.
        pub fn button(self, name: &str, x: i32, y: i32, width: i32, height: i32) -> Self {
            self.inner.button(name, x, y, width, height);
            self
        }
        /// The last button's text.
        pub fn label(self, text: &str) -> Self {
            self.inner.label(text);
            self
        }
        /// Closes the screen when its block is gone or the player walks away.
        pub fn reach_from_block(self) -> Self {
            self.inner.reach_from_block();
            self
        }
        /// Runs at the screen's next tick after a button press (before `on_tick`), with the button's name.
        pub fn on_button(self, hook: impl Fn(&MenuContext<'_>, &str) + Send + Sync + 'static) -> Self {
            let n = BUTTON.with_borrow_mut(|v| {
                v.push(Box::new(hook));
                u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
            });
            self.inner.on_button(n);
            self
        }
        /// Runs every tick while the screen is open, for each player who has it open.
        pub fn on_tick(self, hook: impl Fn(&MenuContext<'_>) + Send + Sync + 'static) -> Self {
            let n = TICK.with_borrow_mut(|v| {
                v.push(Box::new(hook));
                u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
            });
            self.inner.on_tick(n);
            self
        }
        /// Adds the screen; mistakes are reported when registration ends.
        pub fn register(self) -> ModMenu {
            ModMenu(self.inner.register())
        }
    }

    /// What a screen's hooks get: its slots and progress bars by name. A name the screen doesn't have fails
    /// the hook.
    pub struct MenuContext<'a>(&'a host_hooks::MenuContext);

    impl MenuContext<'_> {
        /// The player as an entity, to read and change: `ctx.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
        #[must_use]
        pub fn player(&self) -> crate::events_ii::EntityView {
            crate::events_ii::EntityView::player(self.player_id())
        }
        /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
        pub fn play_sound(&self, sound: impl AsRef<str>) {
            super::host_hooks::play_sound_to(&self.player_id(), sound.as_ref());
        }
        /// Sends `data` to the mod's client part in this player's game, on `channel` (when the hook returns);
        /// dropped for a player whose game doesn't run it (`has_client_code`).
        pub fn send_to_client(&self, channel: &str, data: &[u8]) {
            self.0.send_to_client(channel, data);
        }
        /// Whether the mod's client code runs in this player's game: they have Weld Client and it hasn't been
        /// switched off. Without it the mod still works, without its client extras.
        #[must_use]
        pub fn has_client_code(&self) -> bool {
            self.0.has_client_code()
        }
        /// The player's HUD: the mod's elements (`Registrar::hud`).
        #[must_use]
        pub fn hud(&self) -> super::hud::Hud<'_> {
            super::hud::Hud(self.0)
        }
        #[must_use]
        pub fn player_name(&self) -> String {
            self.0.player_name()
        }
        /// The player's id (a UUID).
        #[must_use]
        pub fn player_id(&self) -> String {
            self.0.player_id()
        }
        /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
        #[must_use]
        pub fn allowed(&self, permission: &crate::permissions::Permission) -> bool {
            permission.allows(&self.player_id())
        }
        /// Sends the player a line in chat (when the hook returns).
        pub fn tell_player(&self, message: &str) {
            self.0.tell_player(message);
        }
        /// Where the block the screen was opened from is (`reach_from_block` screens).
        #[must_use]
        pub fn pos(&self) -> Option<Pos> {
            self.0.pos().map(super::hooks::pos)
        }
        /// The world, to change it (applied when the hook returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
        /// What's in a slot.
        #[must_use]
        pub fn item(&self, slot: &str) -> Held {
            Held(self.0.item(slot))
        }
        #[must_use]
        pub fn count(&self, slot: &str) -> i32 {
            self.0.count(slot)
        }
        /// Removes up to `n`; returns how many were removed.
        pub fn remove(&self, slot: &str, n: i32) -> i32 {
            self.0.remove(slot, n)
        }
        /// Puts up to `n` of `item` in; returns how many didn't fit.
        pub fn insert(&self, slot: &str, item: &str, n: i32) -> i32 {
            self.0.insert(slot, item, n)
        }
        /// Puts an item with its values in a slot; returns how many didn't fit.
        pub fn insert_item(&self, slot: &str, item: crate::Item) -> i32 {
            self.0.insert_item(slot, &item.0)
        }
        /// Sets a value of the item in a slot, at once; read it with `charge.get(&ctx.item("wand"))`.
        pub fn set_value<T: serde::Serialize + serde::de::DeserializeOwned>(&self, slot: &str, data: &crate::saved::ItemData<T>, value: T) {
            if let Some(bytes) = data.bytes(&value) {
                self.0.set_item_data(slot, data.key(), Some(&bytes));
            }
        }
        /// Removes one.
        pub fn remove_value<T: serde::Serialize + serde::de::DeserializeOwned>(&self, slot: &str, data: &crate::saved::ItemData<T>) {
            self.0.set_item_data(slot, data.key(), None);
        }
        /// Moves `n`, all or nothing.
        pub fn move_items(&self, from: &str, to: &str, n: i32) -> bool {
            self.0.move_items(from, to, n)
        }
        /// Turns `n` items of one slot into `m` of `item` in another, both or neither: `false` (and nothing changed)
        /// when `from` has fewer than `n` or `to` has no room for `m`.
        pub fn convert(&self, from: &str, n: i32, to: &str, item: &str, m: i32) -> bool {
            self.0.convert(from, n, to, item, m)
        }
        /// The names of a grid's slots, "items.0" and on. The other calls take the grid's own name too, for all its slots.
        #[must_use]
        pub fn slots(&self, group: &str) -> Vec<String> {
            self.0.slots(group)
        }
        /// What the item in a slot becomes in a furnace, by the server's recipes (mods' and data packs' too): `how` is
        /// "smelting", "blasting", "smoking" or "campfire_cooking".
        #[must_use]
        pub fn cooked(&self, how: &str, slot: &str) -> Option<super::hooks::Cooked> {
            self.0.cooked(how, slot)
        }
        /// The kind's recipe (`Registrar::recipe_kind`) that fits what's in these slots; a grid's name is all its slots. Every full slot is used by
        /// one of its ingredients. One that needs a tool isn't found: see `recipe_with_tool`.
        #[must_use]
        pub fn recipe(&self, kind: crate::recipe_kinds::ModRecipeKind, slots: &[&str]) -> Option<crate::recipe_kinds::KindRecipe> {
            let slots: Vec<String> = slots.iter().map(|s| (*s).to_owned()).collect();
            self.0.recipe(kind.key(), &slots, None).map(|r| crate::recipe_kinds::found(r, slots))
        }
        /// As `recipe`, also one that needs this tool: `ctx.held()`, or a slot's `ctx.item("tool")`.
        #[must_use]
        pub fn recipe_with_tool(&self, kind: crate::recipe_kinds::ModRecipeKind, slots: &[&str], tool: &crate::hooks::Held) -> Option<crate::recipe_kinds::KindRecipe> {
            let slots: Vec<String> = slots.iter().map(|s| (*s).to_owned()).collect();
            self.0.recipe(kind.key(), &slots, Some(&tool.0)).map(|r| crate::recipe_kinds::found(r, slots))
        }
        /// Makes a recipe once: takes its ingredients (an empty bucket stays) and puts its results in `to`, by their chances. All or nothing:
        /// `false` when the slots changed or `to` hasn't room for every result.
        pub fn craft(&self, recipe: &crate::recipe_kinds::KindRecipe, to: &str) -> bool {
            self.0.craft(&recipe.id, &recipe.slots, to)
        }
        /// How long the item in a slot burns as fuel, in ticks; 0 when it's none.
        #[must_use]
        pub fn fuel_ticks(&self, slot: &str) -> i32 {
            self.0.fuel_ticks(slot)
        }
        /// Moves up to `n` of the items in the player's main hand into a slot, as they are (enchantments and all), as far as
        /// the slot accepts them; returns how many moved. In creative mode the hand keeps them.
        pub fn put_held(&self, slot: &str, n: i32) -> i32 {
            self.0.put_held(slot, n)
        }
        /// Moves up to `n` items from a slot to the player, as they are, as far as they fit; returns how many moved.
        pub fn give(&self, slot: &str, n: i32) -> i32 {
            self.0.give(slot, n)
        }
        /// A progress bar's value.
        #[must_use]
        pub fn data(&self, name: &str) -> i32 {
            self.0.data(name)
        }
        /// Sets a progress bar's value (kept within 0 and its max).
        pub fn set_data(&self, name: &str, value: i32) {
            self.0.set_data(name, value);
        }
    }

    #[doc(hidden)]
    pub fn __call_button(n: u32, button: &str, ctx: &host_hooks::MenuContext) {
        let ran = BUTTON.with_borrow(|v| v.get(n as usize).map(|h| h(&MenuContext(ctx), button)));
        ran.unwrap_or_else(|| panic!("the server asked for on_button hook {n}, which this mod never registered"));
    }

    #[doc(hidden)]
    pub fn __call_tick(n: u32, ctx: &host_hooks::MenuContext) {
        let ran = TICK.with_borrow(|v| v.get(n as usize).map(|h| h(&MenuContext(ctx))));
        ran.unwrap_or_else(|| panic!("the server asked for a menu on_tick hook {n}, which this mod never registered"));
    }
}

/// HUD elements (client.md 8d): a bar, a line of text or an icon, placed on the screen; a hook with a player
/// sets them for that player (`ctx.hud()`). Weld Client draws them.
pub mod hud {
    use super::bindings::weld::api::{hooks as host_hooks, registrar as host};

    /// Where on the screen an element is placed from: `x` and `y` are its offset from that point.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum Anchor {
        #[default]
        TopLeft,
        TopCenter,
        TopRight,
        CenterLeft,
        Center,
        CenterRight,
        BottomLeft,
        BottomCenter,
        BottomRight,
    }

    /// A HUD element a mod registered.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ModHud(pub(crate) u32);

    /// An element being built: one of `bar`, `text` or `icon`, then `at`.
    pub struct HudBuilder {
        pub(crate) inner: host::HudBuilder,
    }

    impl HudBuilder {
        /// A bar: a GUI sprite (`assets/<mod>/textures/gui/sprites/<path>.png`) drawn as far as its value.
        pub fn bar(self, sprite: &str) -> Self {
            self.inner.bar(sprite);
            self
        }
        /// A line of text, up to `max_chars` characters (longer text is cut).
        pub fn text(self, max_chars: u32) -> Self {
            self.inner.text(max_chars);
            self
        }
        /// An icon: a GUI sprite, shown or hidden.
        pub fn icon(self, sprite: &str) -> Self {
            self.inner.icon(sprite);
            self
        }
        /// Where it's drawn: `x`, `y` GUI pixels from the anchor (top left until set).
        pub fn at(self, anchor: Anchor, x: i32, y: i32) -> Self {
            let a = match anchor {
                Anchor::TopLeft => host::Anchor::TopLeft,
                Anchor::TopCenter => host::Anchor::TopCenter,
                Anchor::TopRight => host::Anchor::TopRight,
                Anchor::CenterLeft => host::Anchor::CenterLeft,
                Anchor::Center => host::Anchor::Center,
                Anchor::CenterRight => host::Anchor::CenterRight,
                Anchor::BottomLeft => host::Anchor::BottomLeft,
                Anchor::BottomCenter => host::Anchor::BottomCenter,
                Anchor::BottomRight => host::Anchor::BottomRight,
            };
            self.inner.at(a, x, y);
            self
        }
        /// Adds the element; mistakes are reported when registration ends.
        pub fn register(self) -> ModHud {
            ModHud(self.inner.register())
        }
    }

    /// A context that can set the player's HUD.
    #[doc(hidden)]
    pub trait SetHud {
        fn set(&self, hud: u32, value: &host_hooks::HudValue);
    }

    macro_rules! sets_hud {
        ($($ty:ident),*) => {$(
            impl SetHud for host_hooks::$ty {
                fn set(&self, hud: u32, value: &host_hooks::HudValue) {
                    self.set_hud(hud, value);
                }
            }
        )*};
    }
    sets_hud!(UseContext, MenuContext, KeyContext, MessageContext, BreakEvent, BrokenEvent, PlacedEvent, JoinedEvent, UseEvent, PlayerEvent);

    /// A player's HUD, from a hook that has one (`ctx.hud()`). Changes are sent when the hook returns; the
    /// wrong setter for an element fails the hook.
    pub struct Hud<'a>(pub(crate) &'a dyn SetHud);

    impl Hud<'_> {
        /// Shows a bar filled to `value` (0 to 1).
        pub fn set(&self, hud: ModHud, value: f32) {
            self.0.set(hud.0, &host_hooks::HudValue::Bar(value));
        }
        /// Shows a text, cut to the element's length.
        pub fn set_text(&self, hud: ModHud, text: &str) {
            self.0.set(hud.0, &host_hooks::HudValue::Text(text.to_owned()));
        }
        /// Shows an icon.
        pub fn show(&self, hud: ModHud) {
            self.0.set(hud.0, &host_hooks::HudValue::Show);
        }
        /// Hides an element.
        pub fn hide(&self, hud: ModHud) {
            self.0.set(hud.0, &host_hooks::HudValue::Hide);
        }
    }
}

/// Keys (client.md 8d): key bindings in the Controls screen under the mod's name, with hooks for when a
/// player presses and releases them. Weld Client sends the presses.
pub mod keys {
    use std::cell::RefCell;

    use super::bindings::weld::api::{hooks as host_hooks, registrar as host};
    use super::hooks::{Pos, World};

    /// A key a mod registered.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ModKey(pub(crate) u32);

    type KeyHook = Box<dyn Fn(&KeyContext<'_>) + Send + Sync>;

    thread_local! {
        static HOOKS: RefCell<Vec<KeyHook>> = const { RefCell::new(Vec::new()) };
    }

    fn store(hook: impl Fn(&KeyContext<'_>) + Send + Sync + 'static) -> u32 {
        HOOKS.with_borrow_mut(|v| {
            v.push(Box::new(hook));
            u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
        })
    }

    /// A key being built.
    pub struct KeyBuilder {
        pub(crate) inner: host::KeyBuilder,
    }

    impl KeyBuilder {
        /// Its name in the Controls screen (else made from its id: `show_time` is "Show time").
        pub fn name(self, name: &str) -> Self {
            self.inner.name(name);
            self
        }
        /// The key it's on until the player changes it, as vanilla names keys: `key.keyboard.k`. None until set.
        pub fn default_key(self, key: &str) -> Self {
            self.inner.default_key(key);
            self
        }
        /// Runs when the player presses the key (outside screens: opening a screen releases every key).
        pub fn on_pressed(self, hook: impl Fn(&KeyContext<'_>) + Send + Sync + 'static) -> Self {
            self.inner.on_pressed(store(hook));
            self
        }
        /// Runs when the player lets go of the key, or it's let go for them (a screen opened, they died or left).
        pub fn on_released(self, hook: impl Fn(&KeyContext<'_>) + Send + Sync + 'static) -> Self {
            self.inner.on_released(store(hook));
            self
        }
        /// Runs every `every` ticks while the player holds the key (first `every` ticks after `on_pressed`):
        /// 1 is every tick, 20 once a second.
        pub fn on_held(self, every: u32, hook: impl Fn(&KeyContext<'_>) + Send + Sync + 'static) -> Self {
            self.inner.on_held(every, store(hook));
            self
        }
        /// Adds the key; mistakes are reported when registration ends.
        pub fn register(self) -> ModKey {
            ModKey(self.inner.register())
        }
    }

    /// What a key's hooks get: the player who pressed or released it.
    pub struct KeyContext<'a>(&'a host_hooks::KeyContext);

    impl KeyContext<'_> {
        /// The player as an entity, to read and change: `ctx.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
        #[must_use]
        pub fn player(&self) -> crate::events_ii::EntityView {
            crate::events_ii::EntityView::player(self.player_id())
        }
        /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
        pub fn play_sound(&self, sound: impl AsRef<str>) {
            super::host_hooks::play_sound_to(&self.player_id(), sound.as_ref());
        }
        /// Sends `data` to the mod's client part in this player's game, on `channel` (when the hook returns);
        /// dropped for a player whose game doesn't run it (`has_client_code`).
        pub fn send_to_client(&self, channel: &str, data: &[u8]) {
            self.0.send_to_client(channel, data);
        }
        /// Whether the mod's client code runs in this player's game: they have Weld Client and it hasn't been
        /// switched off. Without it the mod still works, without its client extras.
        #[must_use]
        pub fn has_client_code(&self) -> bool {
            self.0.has_client_code()
        }
        /// The player's HUD: the mod's elements (`Registrar::hud`).
        #[must_use]
        pub fn hud(&self) -> super::hud::Hud<'_> {
            super::hud::Hud(self.0)
        }
        /// The player's name.
        #[must_use]
        pub fn player_name(&self) -> String {
            self.0.player_name()
        }
        /// The player's id (a UUID).
        #[must_use]
        pub fn player_id(&self) -> String {
            self.0.player_id()
        }
        /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
        #[must_use]
        pub fn allowed(&self, permission: &crate::permissions::Permission) -> bool {
            permission.allows(&self.player_id())
        }
        /// Where the player is.
        #[must_use]
        pub fn pos(&self) -> Pos {
            super::hooks::pos(self.0.pos())
        }
        /// Sends the player a chat message (when the hook returns).
        pub fn tell_player(&self, message: &str) {
            self.0.tell_player(message);
        }
        /// Gives the player `count` of an item; what doesn't fit drops at their feet.
        pub fn give(&self, item: &str, count: i32) {
            self.0.give(item, count);
        }
        /// The player's world, to change it (applied when the hook returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
        /// Opens one of the mod's screens for the player when the hook returns, in place of one that's open. `false` when it can't open: the
        /// player has no Weld Client, or the screen didn't register.
        pub fn open_menu(&self, menu: super::menus::ModMenu, title: &str) -> bool {
            self.0.open_menu(menu.0, title)
        }
    }

    #[doc(hidden)]
    pub fn __call_key(n: u32, ctx: &host_hooks::KeyContext) {
        let ran = HOOKS.with_borrow(|v| v.get(n as usize).map(|h| h(&KeyContext(ctx))));
        ran.unwrap_or_else(|| panic!("the server asked for key hook {n}, which this mod never registered"));
    }
}

/// Messages from the mod's client part (client.md 8f): `reg.on_client_message(channel, hook)`; answer with
/// `ctx.send_to_client(..)`.
pub mod messages {
    use std::cell::RefCell;

    use super::bindings::weld::api::hooks as host_hooks;
    use super::hooks::{Pos, World};

    type MessageHook = Box<dyn Fn(&MessageContext<'_>, &[u8]) + Send + Sync>;

    thread_local! {
        static HOOKS: RefCell<Vec<MessageHook>> = const { RefCell::new(Vec::new()) };
    }

    pub(crate) fn store(hook: impl Fn(&MessageContext<'_>, &[u8]) + Send + Sync + 'static) -> u32 {
        HOOKS.with_borrow_mut(|v| {
            v.push(Box::new(hook));
            u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
        })
    }

    /// What `on_client_message` hooks get: the player whose client part sent the message.
    pub struct MessageContext<'a>(pub(crate) &'a host_hooks::MessageContext);

    impl MessageContext<'_> {
        /// The player as an entity, to read and change: `ctx.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
        #[must_use]
        pub fn player(&self) -> crate::events_ii::EntityView {
            crate::events_ii::EntityView::player(self.player_id())
        }
        /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
        pub fn play_sound(&self, sound: impl AsRef<str>) {
            super::host_hooks::play_sound_to(&self.player_id(), sound.as_ref());
        }
        /// Sends `data` to the mod's client part in this player's game, on `channel` (when the hook returns);
        /// dropped for a player whose game doesn't run it (`has_client_code`).
        pub fn send_to_client(&self, channel: &str, data: &[u8]) {
            self.0.send_to_client(channel, data);
        }
        /// Whether the mod's client code runs in this player's game: they have Weld Client and it hasn't been
        /// switched off. Without it the mod still works, without its client extras.
        #[must_use]
        pub fn has_client_code(&self) -> bool {
            self.0.has_client_code()
        }
        /// The player's HUD: the mod's elements (`Registrar::hud`).
        #[must_use]
        pub fn hud(&self) -> super::hud::Hud<'_> {
            super::hud::Hud(self.0)
        }
        /// The player's name.
        #[must_use]
        pub fn player_name(&self) -> String {
            self.0.player_name()
        }
        /// The player's id (a UUID).
        #[must_use]
        pub fn player_id(&self) -> String {
            self.0.player_id()
        }
        /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
        #[must_use]
        pub fn allowed(&self, permission: &crate::permissions::Permission) -> bool {
            permission.allows(&self.player_id())
        }
        /// Where the player is.
        #[must_use]
        pub fn pos(&self) -> Pos {
            super::hooks::pos(self.0.pos())
        }
        /// Sends the player a chat message (when the hook returns).
        pub fn tell_player(&self, message: &str) {
            self.0.tell_player(message);
        }
        /// Gives the player `count` of an item; what doesn't fit drops at their feet.
        pub fn give(&self, item: &str, count: i32) {
            self.0.give(item, count);
        }
        /// The player's world, to change it (applied when the hook returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
    }

    #[doc(hidden)]
    pub fn __call_client_message(n: u32, data: &[u8], ctx: &host_hooks::MessageContext) {
        let ran = HOOKS.with_borrow(|v| v.get(n as usize).map(|h| h(&MessageContext(ctx), data)));
        ran.unwrap_or_else(|| panic!("the server asked for message hook {n}, which this mod never registered"));
    }
}

/// A mod's own permissions (api.md 9d-2): `let vein = reg.permission("vein_mine").everyone();`, then
/// `ev.allowed(&vein)` in a hook.
pub mod permissions {
    use super::bindings::weld::api::hooks as host;

    /// A permission a mod declared (`Registrar::permission`); ask it with a hook's `allowed`, or `allows` by id.
    #[derive(Debug, Clone, Copy)]
    pub struct Permission {
        pub(crate) name: &'static str,
        everyone: bool,
    }

    impl Permission {
        pub(crate) const fn new(name: &'static str) -> Self {
            Self { name, everyone: false }
        }
        /// Allowed for everyone unless a group or rule denies it (else: ops, and groups given it).
        #[must_use]
        pub const fn everyone(mut self) -> Self {
            self.everyone = true;
            self
        }
        /// Whether a player, by id, has it: for a player who isn't the hook's own (an attacker,
        /// `online_players`). Offline ones are answered from their groups and rules.
        #[must_use]
        pub fn allows(&self, player_id: &str) -> bool {
            self.answer(host::player_allowed(player_id, self.name))
        }
        pub(crate) fn answer(self, set: Option<bool>) -> bool {
            set.unwrap_or(self.everyone)
        }
    }
}

/// Commands (api.md 9d): `reg.command("gems").executes(|cmd| ..).then(literal("reset")..).register()`.
pub mod commands {
    use std::cell::RefCell;

    use super::bindings::weld::api::{hooks as host_hooks, registrar as host};
    use super::events_ii::{EntityView, OnlinePlayer};
    use super::hooks::{Held, Pos, State, World, host_pos, pos};

    type CommandHook = Box<dyn Fn(&CommandEvent<'_>) -> Result<i32, CommandError> + Send + Sync>;
    type SuggestHook = Box<dyn Fn(&SuggestContext<'_>) -> Vec<String> + Send + Sync>;

    thread_local! {
        static COMMANDS: RefCell<Vec<CommandHook>> = const { RefCell::new(Vec::new()) };
        static SUGGESTS: RefCell<Vec<SuggestHook>> = const { RefCell::new(Vec::new()) };
    }

    fn store_command(hook: impl Fn(&CommandEvent<'_>) -> Result<i32, CommandError> + Send + Sync + 'static) -> u32 {
        COMMANDS.with_borrow_mut(|v| {
            v.push(Box::new(hook));
            u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
        })
    }

    fn store_suggest(hook: impl Fn(&SuggestContext<'_>) -> Vec<String> + Send + Sync + 'static) -> u32 {
        SUGGESTS.with_borrow_mut(|v| {
            v.push(Box::new(hook));
            u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
        })
    }

    /// An argument's kind: `Arg::int(1, 64)`, `Arg::player()`. Read the value with the getter its doc names.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Arg {
        kind: &'static str,
        min: Option<f64>,
        max: Option<f64>,
    }

    impl Arg {
        /// A whole number from `min` to `max`. Read with `int`.
        #[must_use]
        pub const fn int(min: i32, max: i32) -> Self {
            Self { kind: "int", min: Some(min as f64), max: Some(max as f64) }
        }
        /// A 64-bit whole number. Read with `long`.
        #[must_use]
        #[expect(clippy::cast_precision_loss, reason = "bounds sent as f64; the server rounds them back")]
        pub const fn long(min: i64, max: i64) -> Self {
            Self { kind: "long", min: Some(min as f64), max: Some(max as f64) }
        }
        /// A decimal number (32-bit). Read with `float`.
        #[must_use]
        pub const fn float(min: f32, max: f32) -> Self {
            Self { kind: "float", min: Some(min as f64), max: Some(max as f64) }
        }
        /// A decimal number from `min` to `max`. Read with `double`.
        #[must_use]
        pub const fn double(min: f64, max: f64) -> Self {
            Self { kind: "double", min: Some(min), max: Some(max) }
        }
        /// A duration, `20`, `5s` or `1d`, at least `min` ticks. Read with `int` (ticks).
        #[must_use]
        pub const fn time(min: i32) -> Self {
            Self { kind: "time", min: Some(min as f64), max: None }
        }
        /// `true` or `false`. Read with `bool`.
        #[must_use]
        pub const fn bool() -> Self {
            Self { kind: "bool", min: None, max: None }
        }
        /// One word. Read with `string`.
        #[must_use]
        pub const fn word() -> Self {
            Self { kind: "word", min: None, max: None }
        }
        /// One word, or a \"quoted text\". Read with `string`.
        #[must_use]
        pub const fn text() -> Self {
            Self { kind: "text", min: None, max: None }
        }
        /// The rest of the line. Read with `string`.
        #[must_use]
        pub const fn rest() -> Self {
            Self { kind: "rest", min: None, max: None }
        }
        /// The rest of the line as a chat message, selectors resolved. Read with `string`.
        #[must_use]
        pub const fn message() -> Self {
            Self { kind: "message", min: None, max: None }
        }
        /// A range, `1..5`. Read with `range`.
        #[must_use]
        pub const fn int_range() -> Self {
            Self { kind: "int_range", min: None, max: None }
        }
        /// A block position (`~` and `^` resolved). Read with `pos`.
        #[must_use]
        pub const fn pos() -> Self {
            Self { kind: "pos", min: None, max: None }
        }
        /// An exact position. Read with `vec3`.
        #[must_use]
        pub const fn vec3() -> Self {
            Self { kind: "vec3", min: None, max: None }
        }
        /// A column, `x z`. Read with `vec2`.
        #[must_use]
        pub const fn vec2() -> Self {
            Self { kind: "vec2", min: None, max: None }
        }
        /// A rotation, `yaw pitch`. Read with `rotation`.
        #[must_use]
        pub const fn rotation() -> Self {
            Self { kind: "rotation", min: None, max: None }
        }
        /// Axes, `xz`. Read with `string`.
        #[must_use]
        pub const fn swizzle() -> Self {
            Self { kind: "swizzle", min: None, max: None }
        }
        /// A heightmap. Read with `string`.
        #[must_use]
        pub const fn heightmap() -> Self {
            Self { kind: "heightmap", min: None, max: None }
        }
        /// `feet` or `eyes`. Read with `string`.
        #[must_use]
        pub const fn entity_anchor() -> Self {
            Self { kind: "entity_anchor", min: None, max: None }
        }
        /// A world. Read with `string` (its dimension).
        #[must_use]
        pub const fn world() -> Self {
            Self { kind: "world", min: None, max: None }
        }
        /// A domain. Read with `string`.
        #[must_use]
        pub const fn domain() -> Self {
            Self { kind: "domain", min: None, max: None }
        }
        /// One entity. Read with `entity`.
        #[must_use]
        pub const fn entity() -> Self {
            Self { kind: "entity", min: None, max: None }
        }
        /// Entities. Read with `entities`.
        #[must_use]
        pub const fn entities() -> Self {
            Self { kind: "entities", min: None, max: None }
        }
        /// One online player. Read with `player`.
        #[must_use]
        pub const fn player() -> Self {
            Self { kind: "player", min: None, max: None }
        }
        /// Online players. Read with `players`.
        #[must_use]
        pub const fn players() -> Self {
            Self { kind: "players", min: None, max: None }
        }
        /// Players by name, offline ones too. Read with `profiles`.
        #[must_use]
        pub const fn profiles() -> Self {
            Self { kind: "profiles", min: None, max: None }
        }
        /// One scoreboard name. Read with `names`.
        #[must_use]
        pub const fn score_holder() -> Self {
            Self { kind: "score_holder", min: None, max: None }
        }
        /// Scoreboard names. Read with `names`.
        #[must_use]
        pub const fn score_holders() -> Self {
            Self { kind: "score_holders", min: None, max: None }
        }
        /// An objective's name. Read with `string`.
        #[must_use]
        pub const fn objective() -> Self {
            Self { kind: "objective", min: None, max: None }
        }
        /// A summonable entity type. Read with `string`.
        #[must_use]
        pub const fn entity_type() -> Self {
            Self { kind: "entity_type", min: None, max: None }
        }
        /// An entity tag name. Read with `string`.
        #[must_use]
        pub const fn entity_tag() -> Self {
            Self { kind: "entity_tag", min: None, max: None }
        }
        /// A block state. Read with `block_state`.
        #[must_use]
        pub const fn block_state() -> Self {
            Self { kind: "block_state", min: None, max: None }
        }
        /// A block test. Read with `block_test`.
        #[must_use]
        pub const fn block_test() -> Self {
            Self { kind: "block_test", min: None, max: None }
        }
        /// An item with components. Read with `item`.
        #[must_use]
        pub const fn item() -> Self {
            Self { kind: "item", min: None, max: None }
        }
        /// An item test. Read with `item_test`.
        #[must_use]
        pub const fn item_test() -> Self {
            Self { kind: "item_test", min: None, max: None }
        }
        /// A text component. Read with `string` (plain text).
        #[must_use]
        pub const fn text_component() -> Self {
            Self { kind: "text_component", min: None, max: None }
        }
        /// NBT. Read with `string` (SNBT).
        #[must_use]
        pub const fn nbt() -> Self {
            Self { kind: "nbt", min: None, max: None }
        }
        /// An NBT path. Read with `string`.
        #[must_use]
        pub const fn nbt_path() -> Self {
            Self { kind: "nbt_path", min: None, max: None }
        }
        /// A biome or biome tag. Read with `string`.
        #[must_use]
        pub const fn biome() -> Self {
            Self { kind: "biome", min: None, max: None }
        }
        /// A structure or structure tag. Read with `string`.
        #[must_use]
        pub const fn structure() -> Self {
            Self { kind: "structure", min: None, max: None }
        }
        /// An enchantment. Read with `string`.
        #[must_use]
        pub const fn enchantment() -> Self {
            Self { kind: "enchantment", min: None, max: None }
        }
        /// A mob effect. Read with `string`.
        #[must_use]
        pub const fn mob_effect() -> Self {
            Self { kind: "mob_effect", min: None, max: None }
        }
        /// A damage type. Read with `string`.
        #[must_use]
        pub const fn damage_type() -> Self {
            Self { kind: "damage_type", min: None, max: None }
        }
        /// A sound id. Read with `string`.
        #[must_use]
        pub const fn sound() -> Self {
            Self { kind: "sound", min: None, max: None }
        }
        /// An advancement id. Read with `string`.
        #[must_use]
        pub const fn advancement() -> Self {
            Self { kind: "advancement", min: None, max: None }
        }
        /// A world clock id. Read with `string`.
        #[must_use]
        pub const fn world_clock() -> Self {
            Self { kind: "world_clock", min: None, max: None }
        }
        /// A timeline id. Read with `string`.
        #[must_use]
        pub const fn timeline() -> Self {
            Self { kind: "timeline", min: None, max: None }
        }
        /// A time marker id. Read with `string`.
        #[must_use]
        pub const fn time_marker() -> Self {
            Self { kind: "time_marker", min: None, max: None }
        }
        /// A command storage id. Read with `string`.
        #[must_use]
        pub const fn storage_key() -> Self {
            Self { kind: "storage_key", min: None, max: None }
        }
        /// A game mode. Read with `string`.
        #[must_use]
        pub const fn game_mode() -> Self {
            Self { kind: "game_mode", min: None, max: None }
        }
        /// A swing animation. Read with `string`.
        #[must_use]
        pub const fn swing_animation() -> Self {
            Self { kind: "swing_animation", min: None, max: None }
        }
    }

    enum Kind {
        Literal(String),
        Argument(String, Arg),
    }

    /// A part of a command: `literal("reset")` or `argument("player", Arg::player())`.
    pub struct Node {
        kind: Kind,
        executes: Option<u32>,
        needs_permission: bool,
        optional: bool,
        suggest: Vec<String>,
        suggest_with: Option<u32>,
        children: Vec<Node>,
    }

    const fn node(kind: Kind) -> Node {
        Node { kind, executes: None, needs_permission: false, optional: false, suggest: Vec::new(), suggest_with: None, children: Vec::new() }
    }

    /// A fixed word: `/gems reset`.
    #[must_use]
    pub fn literal(name: &str) -> Node {
        node(Kind::Literal(name.to_owned()))
    }

    /// A value the player types, read by `name`.
    #[must_use]
    pub fn argument(name: &str, arg: Arg) -> Node {
        node(Kind::Argument(name.to_owned(), arg))
    }

    impl Node {
        /// What can follow it.
        #[must_use]
        pub fn then(mut self, child: Self) -> Self {
            self.children.push(child);
            self
        }
        /// What runs when the command ends here.
        #[must_use]
        pub fn executes(mut self, hook: impl Fn(&CommandEvent<'_>) -> Result<i32, CommandError> + Send + Sync + 'static) -> Self {
            self.executes = Some(store_command(hook));
            self
        }
        /// A literal with its own permission, `<mod>.command.<command>.<path>`.
        #[must_use]
        pub const fn needs_permission(mut self) -> Self {
            self.needs_permission = true;
            self
        }
        /// The last argument of a path may be left out (read it with an `opt_` getter).
        #[must_use]
        pub const fn optional(mut self) -> Self {
            self.optional = true;
            self
        }
        /// Fixed completions for an argument.
        #[must_use]
        pub fn suggest<'s>(mut self, list: impl IntoIterator<Item = &'s str>) -> Self {
            self.suggest.extend(list.into_iter().map(str::to_owned));
            self
        }
        /// Completions from code: every candidate, given who's asking.
        #[must_use]
        pub fn suggest_with(mut self, hook: impl Fn(&SuggestContext<'_>) -> Vec<String> + Send + Sync + 'static) -> Self {
            self.suggest_with = Some(store_suggest(hook));
            self
        }

        /// Sends this node and its children to the server, under node `parent`.
        fn send(self, b: &host::CommandBuilder, parent: u32) {
            let id = match &self.kind {
                Kind::Literal(name) => b.node(parent, &host::NodeKind::Literal(name.clone())),
                Kind::Argument(name, arg) => {
                    let spec = host::ArgSpec { kind: arg.kind.to_owned(), min: arg.min, max: arg.max };
                    b.node(parent, &host::NodeKind::Argument((name.clone(), spec)))
                }
            };
            self.flags(b, id);
            for child in self.children {
                child.send(b, id);
            }
        }

        fn flags(&self, b: &host::CommandBuilder, id: u32) {
            if let Some(h) = self.executes {
                b.executes(id, h);
            }
            if self.needs_permission {
                b.needs_permission(id);
            }
            if self.optional {
                b.optional(id);
            }
            if !self.suggest.is_empty() {
                b.suggest(id, &self.suggest);
            }
            if let Some(h) = self.suggest_with {
                b.suggest_with(id, h);
            }
        }
    }

    /// Builds a command: `reg.command("gems").everyone().executes(..).then(..).register()`.
    pub struct CommandBuilder {
        pub(crate) name: String,
        everyone: bool,
        aliases: Vec<String>,
        root: Node,
    }

    impl CommandBuilder {
        pub(crate) fn new(name: &str) -> Self {
            Self { name: name.to_owned(), everyone: false, aliases: Vec::new(), root: literal(name) }
        }
        /// Allowed for everyone unless a group denies it (else: ops, and groups given it).
        #[must_use]
        pub const fn everyone(mut self) -> Self {
            self.everyone = true;
            self
        }
        /// Another name for it.
        #[must_use]
        pub fn alias(mut self, name: &str) -> Self {
            self.aliases.push(name.to_owned());
            self
        }
        /// What runs for the bare command.
        #[must_use]
        pub fn executes(mut self, hook: impl Fn(&CommandEvent<'_>) -> Result<i32, CommandError> + Send + Sync + 'static) -> Self {
            self.root = self.root.executes(hook);
            self
        }
        /// What can follow the name.
        #[must_use]
        pub fn then(mut self, child: Node) -> Self {
            self.root.children.push(child);
            self
        }
        /// Adds the command; mistakes are reported when registration ends.
        pub fn register(self) {
            let b = host::CommandBuilder::new(&self.name);
            if self.everyone {
                b.everyone();
            }
            for a in &self.aliases {
                b.alias(a);
            }
            self.root.flags(&b, 0);
            for child in self.root.children {
                child.send(&b, 0);
            }
            b.register();
        }
    }

    /// A command's red reply: `Err(cmd.fail("No such home."))`, or `?` on a getter.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct CommandError(String);

    impl CommandError {
        /// The reply's text.
        #[must_use]
        pub fn new(text: &str) -> Self {
            Self(text.to_owned())
        }
        /// The reply's text.
        #[must_use]
        pub fn text(&self) -> &str {
            &self.0
        }
    }

    impl From<&str> for CommandError {
        fn from(text: &str) -> Self {
            Self::new(text)
        }
    }

    impl From<String> for CommandError {
        fn from(text: String) -> Self {
            Self(text)
        }
    }

    /// A player named in a command (`Arg::profiles`); `id` is known when they're online.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Profile {
        pub name: String,
        /// A UUID.
        pub id: Option<String>,
    }

    /// A block test from a command.
    pub struct BlockTest(host_hooks::BlockTest);

    impl BlockTest {
        /// Whether the block at `pos` in `world` passes.
        #[must_use]
        pub fn matches(&self, world: &World, at: Pos) -> bool {
            self.0.matches(&world.0, host_pos(at))
        }
        /// Whether a state passes.
        #[must_use]
        pub fn matches_state(&self, state: State) -> bool {
            self.0.matches_state(state.handle())
        }
    }

    /// An item test from a command.
    pub struct ItemTest(host_hooks::ItemTest);

    impl ItemTest {
        /// Whether an item passes.
        #[must_use]
        pub fn matches(&self, item: &Held) -> bool {
            self.0.matches(&item.0)
        }
    }

    fn online(p: host_hooks::OnlinePlayer) -> OnlinePlayer {
        OnlinePlayer { name: p.name, id: p.id, dimension: p.dimension, pos: pos(p.pos) }
    }

    fn missing(name: &str) -> CommandError {
        CommandError(format!("Missing argument `{name}`."))
    }

    /// What a command's executor gets: who ran it, where, its arguments by name, and replies (sent when it
    /// returns).
    pub struct CommandEvent<'a>(&'a host_hooks::CommandEvent);

    macro_rules! getters {
        ($($(#[$doc:meta])* $get:ident, $opt:ident, $host:ident => $ret:ty, |$v:ident| $out:expr;)*) => {
            $(
                $(#[$doc])*
                pub fn $get(&self, name: &str) -> Result<$ret, CommandError> {
                    self.$opt(name)?.ok_or_else(|| missing(name))
                }
                /// The same, for an optional argument: `None` when it was left out.
                pub fn $opt(&self, name: &str) -> Result<Option<$ret>, CommandError> {
                    match self.0.$host(name) {
                        Ok(Some($v)) => Ok(Some($out)),
                        Ok(None) => Ok(None),
                        Err(e) => Err(CommandError(e)),
                    }
                }
            )*
        };
    }

    impl CommandEvent<'_> {
        /// The player who ran it, or as whom (`/execute as`); `None` for the console or a non-player entity.
        #[must_use]
        pub fn player_id(&self) -> Option<String> {
            self.0.player_id()
        }
        /// That player as an entity, to read and change (`EntityView::heal`, `change`, ..).
        #[must_use]
        pub fn source_player(&self) -> Option<EntityView> {
            self.player_id().map(EntityView::player)
        }
        /// That player's name.
        #[must_use]
        pub fn player_name(&self) -> Option<String> {
            self.0.player_name()
        }
        /// Whether whoever started the command has a permission (`Registrar::permission`): under `/execute as`,
        /// the one who typed it, not the target. The console may do everything.
        #[must_use]
        pub fn allowed(&self, permission: &crate::permissions::Permission) -> bool {
            permission.answer(self.0.allowed(permission.name))
        }
        /// The world it runs in.
        #[must_use]
        pub fn source_world(&self) -> World {
            World(self.0.source_world())
        }
        /// The world's dimension, `"minecraft:overworld"`.
        #[must_use]
        pub fn dimension(&self) -> String {
            self.0.dimension()
        }
        /// Where it runs (the block), as `~ ~ ~` means.
        #[must_use]
        pub fn source_pos(&self) -> Pos {
            pos(self.0.source_pos())
        }
        /// A world by its dimension, to read and change it (applied when the hook returns).
        #[must_use]
        pub fn world(&self, dimension: &str) -> Option<World> {
            self.0.world(dimension).map(World)
        }
        /// The players online.
        #[must_use]
        pub fn online_players(&self) -> Vec<OnlinePlayer> {
            self.0.online_players().into_iter().map(online).collect()
        }
        /// Sends a player (by id) a chat message, when the hook returns.
        pub fn tell(&self, player_id: &str, message: &str) {
            self.0.tell(player_id, message);
        }
        /// Replies to whoever ran it (the console gets a log line), when the hook returns.
        pub fn reply(&self, text: &str) {
            self.0.reply(text);
        }
        /// Replies, and tells the other ops (vanilla's "[Name: ...]").
        pub fn reply_admins(&self, text: &str) {
            self.0.reply_admins(text);
        }
        /// A red reply to return: `return Err(cmd.fail("No such home."))`.
        #[must_use]
        pub fn fail(&self, text: &str) -> CommandError {
            CommandError::new(text)
        }
        /// Whether an argument was given (an optional one may be left out).
        #[must_use]
        pub fn has(&self, name: &str) -> bool {
            self.0.has(name)
        }

        getters! {
            /// A `bool` argument.
            bool, opt_bool, get_bool => bool, |v| v;
            /// An `int` or `time` argument (`time` in ticks).
            int, opt_int, get_int => i32, |v| v;
            /// A `long` argument.
            long, opt_long, get_long => i64, |v| v;
            /// A `float` argument.
            float, opt_float, get_float => f32, |v| v;
            /// A `double` argument.
            double, opt_double, get_double => f64, |v| v;
            /// A text argument (and every kind read as text; see `Arg`).
            string, opt_string, get_string => String, |v| v;
            /// An `int_range` argument: its bounds (`None`: open).
            range, opt_range, get_range => (Option<i32>, Option<i32>), |v| v;
            /// A `pos` argument.
            pos, opt_pos, get_pos => Pos, |v| pos(v);
            /// A `vec3` argument: x, y, z.
            vec3, opt_vec3, get_vec3 => (f64, f64, f64), |v| v;
            /// A `vec2` argument: x, z.
            vec2, opt_vec2, get_vec2 => (f64, f64), |v| v;
            /// A `rotation` argument: yaw, pitch.
            rotation, opt_rotation, get_rotation => (f32, f32), |v| v;
            /// A `players` argument (at least one).
            players, opt_players, get_players => Vec<OnlinePlayer>, |v| v.into_iter().map(online).collect();
            /// An `entity` or `entities` argument.
            entities, opt_entities, get_entities => Vec<EntityView>, |v| v.into_iter().map(EntityView).collect();
            /// A `profiles` argument.
            profiles, opt_profiles, get_profiles => Vec<Profile>, |v| v.into_iter().map(|p| Profile { name: p.name, id: p.id }).collect();
            /// A `score_holder` or `score_holders` argument.
            names, opt_names, get_names => Vec<String>, |v| v;
            /// A `block_state` argument.
            block_state, opt_block_state, get_block_state => State, |v| State::from(v);
            /// A `block_test` argument.
            block_test, opt_block_test, get_block_test => BlockTest, |v| BlockTest(v);
            /// An `item` argument (with its components; count 1).
            item, opt_item, get_item => Held, |v| Held(v);
            /// An `item_test` argument.
            item_test, opt_item_test, get_item_test => ItemTest, |v| ItemTest(v);
        }

        /// A `player` argument.
        pub fn player(&self, name: &str) -> Result<OnlinePlayer, CommandError> {
            self.opt_player(name)?.ok_or_else(|| missing(name))
        }
        /// The same, for an optional argument.
        pub fn opt_player(&self, name: &str) -> Result<Option<OnlinePlayer>, CommandError> {
            Ok(self.opt_players(name)?.and_then(|mut v| (!v.is_empty()).then(|| v.swap_remove(0))))
        }
        /// An `entity` argument.
        pub fn entity(&self, name: &str) -> Result<EntityView, CommandError> {
            self.entities(name)?.into_iter().next().ok_or_else(|| missing(name))
        }
    }

    /// What a suggestion hook gets: who's asking and what's typed.
    pub struct SuggestContext<'a>(&'a host_hooks::SuggestContext);

    impl SuggestContext<'_> {
        /// The asking player's id (a UUID).
        #[must_use]
        pub fn player_id(&self) -> String {
            self.0.player_id()
        }
        /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
        #[must_use]
        pub fn allowed(&self, permission: &crate::permissions::Permission) -> bool {
            permission.allows(&self.player_id())
        }
        /// The asking player's name.
        #[must_use]
        pub fn player_name(&self) -> String {
            self.0.player_name()
        }
        /// The whole command typed so far, without the `/`: the earlier arguments are in it.
        #[must_use]
        pub fn input(&self) -> String {
            self.0.input()
        }
        /// What's typed of this argument so far.
        #[must_use]
        pub fn typed(&self) -> String {
            self.0.typed()
        }
    }

    #[doc(hidden)]
    pub fn __call_command(n: u32, cmd: &host_hooks::CommandEvent) -> Result<i32, String> {
        let ran = COMMANDS.with_borrow(|v| v.get(n as usize).map(|h| h(&CommandEvent(cmd))));
        ran.unwrap_or_else(|| panic!("the server asked for command hook {n}, which this mod never registered")).map_err(|e| e.0)
    }

    #[doc(hidden)]
    pub fn __call_suggest(n: u32, ctx: &host_hooks::SuggestContext) -> Vec<String> {
        let ran = SUGGESTS.with_borrow(|v| v.get(n as usize).map(|h| h(&SuggestContext(ctx))));
        ran.unwrap_or_else(|| panic!("the server asked for suggestion hook {n}, which this mod never registered"))
    }
}

/// Kinds of recipes of a mod's own (`Registrar::recipe_kind`): their builder and handle, and a recipe that was found.
pub mod recipe_kinds {
    use super::{host, host_hooks};

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/recipe_model.rs"]
    mod words;
    pub use words::{KindRecipe, RecipeResult};

    /// A kind of recipes a mod registered: `ctx.recipe(polishing, &["input"])`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ModRecipeKind(&'static str);

    impl ModRecipeKind {
        pub(crate) const fn key(self) -> &'static str {
            self.0
        }
        /// The item tag of all its recipes' ingredients: `example_gems:recipe_kinds/polishing`.
        #[must_use]
        pub fn tag(&self) -> String {
            self.0.replacen(':', ":recipe_kinds/", 1)
        }
    }

    /// A kind being made; finish with `register`.
    #[must_use = "finish with .register()"]
    pub struct RecipeKindBuilder {
        spec: words::KindSpec,
    }

    impl RecipeKindBuilder {
        pub(crate) fn new(name: &str) -> Self {
            Self { spec: words::KindSpec::new(name) }
        }
        words::recipe_kind_methods!();
        /// Adds the kind.
        pub fn register(self) -> ModRecipeKind {
            let s = self.spec;
            let parts = host::RecipeKindParts { inputs: s.inputs, results: s.results, numbers: s.numbers, in_order: s.in_order };
            ModRecipeKind(host::recipe_kind(&s.name, &parts).leak())
        }
    }

    pub(crate) fn found(r: host_hooks::KindRecipe, slots: Vec<String>) -> KindRecipe {
        KindRecipe {
            id: r.id,
            slots,
            numbers: r.numbers,
            results: r.results.into_iter().map(|r| RecipeResult { item: r.item, count: r.count, chance: r.chance }).collect(),
            experience: r.experience,
            container: r.container,
        }
    }
}

pub mod prelude {
    pub use super::gear::{Gear, GearSet};
    pub use super::recipe_kinds::{KindRecipe, ModRecipeKind};
    pub use super::attributes::{Change, ModAttribute, WornIn};
    pub use super::effects::{EffectContext, ModEffect, ModPotion};
    pub use super::worn::{BodyPart, Worn, WornBuilder, WornContext};
    pub use super::mobs::{MobKind, MobSounds, ModMob, Spawn};
    pub use super::dimensions::{Land, ModDimension, Portal};
    pub use super::asking::{FoundEvent, GameMode, LookedAt, ModCarried, ModSearch, Vec3};
    pub use super::block_set::{ModBlockSet, Piece};
    pub use super::features::Step;
    pub use super::commands::{Arg, CommandError, CommandEvent, SuggestContext, argument, literal};
    pub use super::events::Verdict;
    pub use super::events_ii::{EntityView, UseVerdict};
    pub use super::hud::{Anchor, ModHud};
    pub use super::particles::{ModParticle, Particle};
    pub use super::sounds::{BlockSounds, Sound, SoundKind};
    pub use super::keys::{KeyContext, ModKey};
    pub use super::messages::MessageContext;
    pub use super::menus::{Fill, MenuContext, ModMenu};
    pub use super::hooks::{Drops, Face, Hand, Held, Pos, State, Used};
    pub use super::loot::{Loot, Tier, Tool};
    pub use super::permissions::Permission;
    pub use super::settings::Setting;
    pub use super::saved::{BlockData, ChunkData, ItemData, EntityData, PlayerData, ServerData, WorldData};
    pub use super::state::ModState;
    pub use super::{BlockBuilder, Item, ItemBuilder, ModBlock, ModItem, OtherBlock, Registrar};
}

/// Attributes (step9g.md): `let luck = reg.attribute("gem_luck").range(0.0, 10.0).on_players().register();`, then
/// `ctx.player().attribute(luck)`, and `ctx.player().change(luck, "charm", Change::Add, 1.0)` to change it.
pub mod attributes {
    use super::{host, host_hooks};

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/attribute.rs"]
    mod words;
    pub use words::{AttributeSpec, Change, ModAttribute, WornIn};

    /// An attribute being added (`Registrar::attribute`).
    #[must_use = "finish the attribute with .register()"]
    pub struct AttributeBuilder {
        pub(crate) name: String,
        pub(crate) spec: AttributeSpec,
    }
    impl AttributeBuilder {
        words::attribute_words!();
        /// Adds the attribute, `<mod id>:<name>`.
        pub fn register(self) -> ModAttribute {
            let s = self.spec;
            let full = host::attribute(&self.name, s.default, s.range, s.on_players, s.on_all, &s.on, s.name.as_deref());
            ModAttribute(Box::leak(full.into_boxed_str()))
        }
    }

    /// A change to one of vanilla's attributes (`Registrar::change_attribute`).
    #[must_use = "finish the change with .register()"]
    pub struct AttributeChange {
        pub(crate) name: String,
        pub(crate) spec: AttributeSpec,
    }
    impl AttributeChange {
        /// The least and the most it can be: `"minecraft:max_health"` stops at 1024 in vanilla. With several mods, the widest of
        /// what they ask for.
        pub const fn range(mut self, min: f64, max: f64) -> Self {
            self.spec.range = Some((min, max));
            self
        }
        /// What this kind of living entity starts with, also one that doesn't have the attribute in vanilla.
        pub fn on(mut self, entity: &str, value: f64) -> Self {
            self.spec.on.push((entity.to_owned(), value));
            self
        }
        /// Makes the change.
        pub fn register(self) {
            host::change_attribute(&self.name, self.spec.range, &self.spec.on);
        }
    }

    pub(crate) const fn how(change: Change) -> host_hooks::ChangeHow {
        match change {
            Change::Add => host_hooks::ChangeHow::Add,
            Change::MultiplyBase => host_hooks::ChangeHow::MultiplyBase,
            Change::MultiplyTotal => host_hooks::ChangeHow::MultiplyTotal,
        }
    }
    pub(crate) const fn worn_in(place: WornIn) -> host::WornIn {
        match place {
            WornIn::Any => host::WornIn::Any,
            WornIn::MainHand => host::WornIn::MainHand,
            WornIn::OffHand => host::WornIn::OffHand,
            WornIn::Hand => host::WornIn::Hand,
            WornIn::Feet => host::WornIn::Feet,
            WornIn::Legs => host::WornIn::Legs,
            WornIn::Chest => host::WornIn::Chest,
            WornIn::Head => host::WornIn::Head,
            WornIn::Armor => host::WornIn::Armor,
            WornIn::Body => host::WornIn::Body,
            WornIn::Saddle => host::WornIn::Saddle,
        }
    }
}

/// Biomes (step9j.md): `reg.biome("ruby_grove").copy_of("minecraft:birch_forest").instead_of("#minecraft:is_forest", 0.1).register()`.
pub mod biomes {
    use super::features::{self, Step};
    use super::host;

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/biome.rs"]
    mod words;
    pub use words::{BiomeSpec, Colored};

    /// The mod's biome, for `Registrar::migrate_rename`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ModBiome(&'static str);
    impl ModBiome {
        /// Its full name, `example_gems:ruby_grove`.
        #[must_use]
        pub const fn name(&self) -> &'static str {
            self.0
        }
    }

    /// A biome being added (`Registrar::biome`).
    #[must_use = "finish the biome with .register()"]
    pub struct BiomeBuilder {
        name: String,
        spec: BiomeSpec,
    }
    impl BiomeBuilder {
        pub(crate) fn new(name: &str) -> Self {
            Self { name: name.to_owned(), spec: BiomeSpec::default() }
        }

        words::biome_words!();

        /// Adds the biome, `<mod id>:<name>`.
        pub fn register(self) -> ModBiome {
            let s = self.spec;
            let color = |c| match c {
                Colored::Sky => host::Colored::Sky,
                Colored::Fog => host::Colored::Fog,
                Colored::Water => host::Colored::Water,
                Colored::WaterFog => host::Colored::WaterFog,
                Colored::Grass => host::Colored::Grass,
                Colored::Leaves => host::Colored::Leaves,
                Colored::DryLeaves => host::Colored::DryLeaves,
            };
            let parts = host::BiomeParts {
                copy_of: s.base,
                rain: s.rain,
                temperature: s.temperature,
                downfall: s.downfall,
                colors: s.colors.into_iter().map(|(c, rgb)| (color(c), rgb)).collect(),
                music: s.music,
                hum: s.hum,
                particles: s.particles,
                features: s.features.into_iter().map(|(f, step)| (f, step.map(features::step))).collect(),
                creatures: s.creatures,
                no_creatures: s.no_creatures,
                no_structures: s.no_structures,
                tags: s.tags,
                instead_of: s.instead_of,
                in_caves: s.in_caves,
                in_caves_of: s.in_caves_of,
                surface_of: s.surface_of,
                replaces: s.replaces,
                ground: s.ground,
                sea_floor: s.sea_floor,
                size: s.size,
            };
            ModBiome(Box::leak(host::biome(&self.name, &parts).into_boxed_str()))
        }
    }
}

/// Dimensions (step9j.md): `reg.dimension("ruby_depths").land(Land::Overworld).biome("ruby_grove", 3).night().register()`.
pub mod dimensions {
    use super::host;

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/dimension.rs"]
    mod words;
    pub use words::{Always, DimensionSpec, Land, Portal};

    /// The mod's dimension, for `entity.send(..)` and `cmd.world(..)`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ModDimension(&'static str);
    impl ModDimension {
        /// Its full name, `example_gems:ruby_depths`.
        #[must_use]
        pub const fn name(&self) -> &'static str {
            self.0
        }
    }
    impl AsRef<str> for ModDimension {
        fn as_ref(&self) -> &str {
            self.0
        }
    }

    /// A dimension being added (`Registrar::dimension`).
    #[must_use = "finish the dimension with .register()"]
    pub struct DimensionBuilder {
        name: String,
        spec: DimensionSpec,
    }
    impl DimensionBuilder {
        pub(crate) fn new(name: &str) -> Self {
            Self { name: name.to_owned(), spec: DimensionSpec::default() }
        }

        words::dimension_words!();

        /// Adds the dimension, `<mod id>:<name>`.
        pub fn register(self) -> ModDimension {
            let s = self.spec;
            let parts = host::DimensionParts {
                land: s.land.map(|l| match l {
                    Land::Overworld => host::Land::Overworld,
                    Land::Nether => host::Land::Nether,
                    Land::End => host::Land::End,
                }),
                biomes: s.biomes,
                if_there: s.if_there,
                everywhere: s.everywhere,
                size: s.size,
                replaces: s.replaces,
                sky: s.sky,
                fog: s.fog,
                light: s.light,
                always: s.always.map(|a| match a {
                    Always::Day => host::Always::Day,
                    Always::Night => host::Always::Night,
                }),
                no_sky: s.no_sky,
                clouds: s.clouds,
                beds: s.beds,
                anchors: s.anchors,
                water_evaporates: s.water_evaporates,
                scale: s.scale,
                no_structures: s.no_structures,
                portal: s.portal.map(|p| (p.frame, p.lit_with, p.color)),
            };
            ModDimension(Box::leak(host::dimension(&self.name, &parts).into_boxed_str()))
        }
    }
}

/// What the world generates (step9h.md): `reg.ore("ruby_ore").replaces("#minecraft:stone_ore_replaceables", "ruby_ore")
/// .vein(5).per_chunk(6).between(-48, 32).register()`, and `reg.generate(..)` for a placed feature from a file.
pub mod features {
    use super::host;

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/ore.rs"]
    mod words;
    pub use words::{OreSpec, OreSpread, Step};

    /// An ore being added (`Registrar::ore`).
    #[must_use = "finish the ore with .register()"]
    pub struct OreBuilder {
        name: String,
        spec: OreSpec,
    }
    impl OreBuilder {
        pub(crate) fn new(name: &str) -> Self {
            Self { name: name.to_owned(), spec: OreSpec::default() }
        }

        words::ore_words!();

        /// Adds the ore: the world generates it from now on, in new chunks.
        pub fn register(self) {
            let s = self.spec;
            let parts = host::OreParts {
                replaces: s.replaces,
                vein: s.vein,
                per_chunk: s.per_chunk,
                one_in: s.one_in,
                between: s.between,
                even: s.spread == OreSpread::Even,
                hidden: s.hidden,
                biomes: s.biomes,
            };
            host::ore(&self.name, &parts);
        }
    }

    #[path = "../../../../mods/steel/weld_api/src/building.rs"]
    mod building;
    pub use building::BuildingSpec;

    /// A building being added (`Registrar::building`).
    #[must_use = "finish the building with .register()"]
    pub struct BuildingBuilder {
        name: String,
        spec: BuildingSpec,
    }
    impl BuildingBuilder {
        pub(crate) fn new(name: &str) -> Self {
            Self { name: name.to_owned(), spec: BuildingSpec::default() }
        }

        building::building_words!();

        /// Adds the building: the world generates it from now on, in new chunks.
        pub fn register(self) {
            let s = self.spec;
            host::building(&self.name, &host::BuildingParts { biomes: s.biomes, every: s.every, underground: s.underground, sunk: s.sunk, processors: s.processors });
        }
    }

    pub(crate) const fn step(step: Step) -> host::Step {
        match step {
            Step::RawGeneration => host::Step::RawGeneration,
            Step::Lakes => host::Step::Lakes,
            Step::LocalModifications => host::Step::LocalModifications,
            Step::UndergroundStructures => host::Step::UndergroundStructures,
            Step::SurfaceStructures => host::Step::SurfaceStructures,
            Step::Strongholds => host::Step::Strongholds,
            Step::UndergroundOres => host::Step::UndergroundOres,
            Step::UndergroundDecoration => host::Step::UndergroundDecoration,
            Step::FluidSprings => host::Step::FluidSprings,
            Step::VegetalDecoration => host::Step::VegetalDecoration,
            Step::TopLayerModification => host::Step::TopLayerModification,
        }
    }
}

/// Enchantments' behaviour (`Registrar::enchantment_code`, step9g.md); the enchantments themselves are data files.
pub mod enchantments {
    use super::events::BrokenEvent;
    use super::events_ii::{DamagedEvent, PlayerTickEvent};
    use super::{Registrar, host};

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/enchantment.rs"]
    mod words;

    /// An enchantment's behaviour. Each call counts by itself: nothing to finish with.
    pub struct EnchantmentCode<'r> {
        reg: &'r mut Registrar,
        name: String,
    }

    impl<'r> EnchantmentCode<'r> {
        pub(crate) fn new(reg: &'r mut Registrar, name: &str) -> Self {
            host::enchantment_code(name);
            Self { reg, name: name.to_owned() }
        }
        words::code_words!();
    }
}

/// Entries of data files that got another name (`Registrar::migrate_rename`).
pub mod migrate {
    /// An entry of the mod's data files: `reg.migrate_rename("ruby_finder", Entry::enchantment("gem_finder"))`.
    #[derive(Debug, Clone, Copy)]
    pub struct Entry<'n>(&'static str, &'n str);

    impl<'n> Entry<'n> {
        /// `data/<mod id>/enchantment/<name>.json`.
        #[must_use]
        pub const fn enchantment(name: &'n str) -> Self {
            Self("enchantment", name)
        }
        /// `data/<mod id>/damage_type/<name>.json`.
        #[must_use]
        pub const fn damage_type(name: &'n str) -> Self {
            Self("damage type", name)
        }
        /// `data/<mod id>/trim_material/<name>.json`.
        #[must_use]
        pub const fn trim_material(name: &'n str) -> Self {
            Self("trim material", name)
        }
        /// `data/<mod id>/trim_pattern/<name>.json`.
        #[must_use]
        pub const fn trim_pattern(name: &'n str) -> Self {
            Self("trim pattern", name)
        }
        /// `data/<mod id>/jukebox_song/<name>.json`, or the song Weld made for a sound.
        #[must_use]
        pub const fn song(name: &'n str) -> Self {
            Self("song", name)
        }
        /// `data/<mod id>/banner_pattern/<name>.json`.
        #[must_use]
        pub const fn banner_pattern(name: &'n str) -> Self {
            Self("banner pattern", name)
        }
    }

    impl super::Renamed for Entry<'_> {
        fn rename(self, old_name: &str) {
            super::host::migrate_entry(self.0, old_name, self.1);
        }
    }
}

/// Mobs (step9i.md): `reg.mob("ruby_golem").health(60.0).attack(8.0).goals(|g| g.float().melee(1.0).stroll(0.6)).register()`.
pub mod mobs {
    use std::cell::RefCell;

    use super::events_ii::{DamagedEvent, DeathEvent, EntityView};
    use super::hooks::{Held, Pos, World};
    use super::{host, host_hooks, loot::Loot};

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/mob.rs"]
    mod words;
    pub use words::{Goals, MobKind, MobSounds, MobSpec, ModMob, Order, RideSpec, Spawn, Targets};

    type TickHook = Box<dyn Fn(&MobContext<'_>) + Send + Sync>;
    type UseHook = Box<dyn Fn(&MobUseContext<'_>) -> bool + Send + Sync>;
    type HurtHook = Box<dyn Fn(&DamagedEvent<'_>) + Send + Sync>;
    type DeathHook = Box<dyn Fn(&DeathEvent<'_>) + Send + Sync>;

    thread_local! {
        static TICKS: RefCell<Vec<TickHook>> = const { RefCell::new(Vec::new()) };
        static USES: RefCell<Vec<UseHook>> = const { RefCell::new(Vec::new()) };
    }

    fn number<T>(v: &mut Vec<T>, hook: T) -> u32 {
        v.push(hook);
        u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
    }

    /// A mob being added (`Registrar::mob`).
    #[must_use = "finish the mob with .register()"]
    pub struct MobBuilder {
        name: String,
        spec: MobSpec,
        drops: Option<Loot>,
        on_tick: Option<(u32, u32)>,
        on_use: Option<u32>,
        on_hurt: Vec<HurtHook>,
        on_death: Vec<DeathHook>,
    }
    impl MobBuilder {
        pub(crate) fn new(name: &str) -> Self {
            Self { name: name.to_owned(), spec: MobSpec::default(), drops: None, on_tick: None, on_use: None, on_hurt: Vec::new(), on_death: Vec::new() }
        }
        words::mob_words!();
        /// What it drops: `Loot::new().item("example_gems:ruby").count(1..=3)`, and so on. Instead, a file of the mod's can say
        /// it, `data/<mod id>/loot_table/entities/<name>.json`. Without either: nothing.
        pub fn drops(mut self, loot: Loot) -> Self {
            self.drops = Some(loot);
            self
        }
        /// Runs every `ticks` ticks for each of them (20 are a second), while its chunk is active and it's alive:
        /// `.on_tick(100, |ctx| ctx.me().heal(1.0))`.
        pub fn on_tick(mut self, ticks: u32, hook: impl Fn(&MobContext<'_>) + Send + Sync + 'static) -> Self {
            self.on_tick = Some((ticks, TICKS.with_borrow_mut(|v| number(v, Box::new(hook)))));
            self
        }
        /// Runs when a player right-clicks one: true when that did something (their arm swings). It then takes the click also when the
        /// answer is false, so what's in their hand isn't used on something behind it.
        pub fn on_use(mut self, hook: impl Fn(&MobUseContext<'_>) -> bool + Send + Sync + 'static) -> Self {
            self.on_use = Some(USES.with_borrow_mut(|v| number(v, Box::new(hook))));
            self
        }
        /// `Registrar::on_entity_damaged`, for this mob only.
        pub fn on_hurt(mut self, hook: impl Fn(&DamagedEvent<'_>) + Send + Sync + 'static) -> Self {
            self.on_hurt.push(Box::new(hook));
            self
        }
        /// `Registrar::on_entity_death`, for this mob only.
        pub fn on_death(mut self, hook: impl Fn(&DeathEvent<'_>) + Send + Sync + 'static) -> Self {
            self.on_death.push(Box::new(hook));
            self
        }
        /// Adds the mob, `<mod id>:<name>`.
        pub fn register(self) -> ModMob {
            let s = self.spec;
            let parts = host::MobParts {
                monster: s.kind == MobKind::Monster,
                animal: s.kind == MobKind::Animal,
                food: s.food,
                ride: s.ride.map(|r| host::RideParts { speed: r.speed, flies: r.flies, seats: r.seats }),
                size: s.size,
                eyes: s.eyes,
                attributes: s.attributes,
                xp: s.xp,
                fire_immune: s.fire_immune,
                despawns: s.despawns,
                sounds: host::MobSounds { like: s.sounds.like, hurt: s.sounds.hurt, death: s.sounds.death, step: s.sounds.step, ambient: s.sounds.ambient },
                goals: s.goals.into_iter().map(|g| g.sent()).map(|(word, n)| (word.to_owned(), n)).collect(),
                targets: s.targets.into_iter().map(|t| t.sent()).map(|(word, whom)| (word.to_owned(), whom)).collect(),
                drops: self.drops.map(|loot| super::changed_loot(&loot).0),
                egg: s.egg,
                text: s.name,
                on_tick: self.on_tick,
                on_use: self.on_use,
                spawns: s
                    .spawns
                    .into_iter()
                    .map(|s| host::MobSpawn { biomes: s.biomes, up_to: s.up_to, every: s.every, group: s.group, new_chunks: s.new_chunks })
                    .collect(),
            };
            let kind: &'static str = Box::leak(host::mob(&self.name, &parts).into_boxed_str());
            for hook in self.on_hurt {
                let hook = move |ev: &DamagedEvent<'_>| {
                    if ev.entity().kind() == kind {
                        hook(ev);
                    }
                };
                host::on_entity_damaged(super::events_ii::add_damaged(Box::new(hook)));
            }
            for hook in self.on_death {
                let hook = move |ev: &DeathEvent<'_>| {
                    if ev.entity().kind() == kind {
                        hook(ev);
                    }
                };
                host::on_entity_death(super::events_ii::add_death(Box::new(hook)));
            }
            ModMob(kind)
        }
    }

    /// What a mob's `.on_tick` gets.
    pub struct MobContext<'a>(&'a host_hooks::MobContext);

    impl MobContext<'_> {
        /// The mob, to read, change and send about: `ctx.me().heal(1.0)`, `ctx.me().walk_to(home, 1.0)`.
        #[must_use]
        pub fn me(&self) -> EntityView {
            EntityView(self.0.me())
        }
        /// Where it is (the block its feet are in).
        #[must_use]
        pub fn pos(&self) -> Pos {
            self.me().pos()
        }
        /// The world it's in, to change it (applied when the hook returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
    }

    /// What a mob's `.on_use` gets: a player's right-click on it.
    pub struct MobUseContext<'a>(&'a host_hooks::MobUseContext);

    impl MobUseContext<'_> {
        /// The mob, to read, change and send about: `ctx.me().heal(1.0)`.
        #[must_use]
        pub fn me(&self) -> EntityView {
            EntityView(self.0.me())
        }
        /// Where it is (the block its feet are in).
        #[must_use]
        pub fn pos(&self) -> Pos {
            self.me().pos()
        }
        /// The world they're in, to change it (applied when the hook returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
        /// Who clicked: `ctx.player().tell("It likes that")`.
        #[must_use]
        pub fn player(&self) -> EntityView {
            EntityView(self.0.player())
        }
        /// What they hold in their main hand, as it was at the click.
        #[must_use]
        pub fn held(&self) -> Held {
            Held(self.0.held())
        }
        /// Takes up to `n` of what they hold, when the hook returns; how many that is. In creative mode their hand keeps them.
        pub fn take_held(&self, n: i32) -> i32 {
            self.0.take_held(n)
        }
    }

    #[doc(hidden)]
    pub fn __call_tick(n: u32, ctx: &host_hooks::MobContext) {
        let ran = TICKS.with_borrow(|v| v.get(n as usize).map(|h| h(&MobContext(ctx))));
        ran.unwrap_or_else(|| panic!("the server asked for mob tick hook {n}, which this mod never registered"));
    }

    #[doc(hidden)]
    pub fn __call_use(n: u32, ctx: &host_hooks::MobUseContext) -> bool {
        let ran = USES.with_borrow(|v| v.get(n as usize).map(|h| h(&MobUseContext(ctx))));
        ran.unwrap_or_else(|| panic!("the server asked for mob use hook {n}, which this mod never registered"))
    }
}

/// Effects and potions (step9g.md): `let sight = reg.effect("ruby_sight").beneficial().every(20, |ctx| ..).register();`, then
/// `ctx.player().give_effect(sight, 600, 1)`; `reg.potion("ruby_sight").effect(sight, 3600, 1).register()` bottles it.
pub mod effects {
    use std::cell::RefCell;

    use super::attributes::Change;
    use super::events_ii::EntityView;
    use super::hooks::{Pos, World};
    use super::{host, host_hooks};

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/effect.rs"]
    mod words;
    pub use words::{EffectKind, EffectSpec, ModEffect, ModPotion, PotionSpec};

    type EffectHook = Box<dyn Fn(&EffectContext<'_>) + Send + Sync>;

    thread_local! {
        static HOOKS: RefCell<Vec<EffectHook>> = const { RefCell::new(Vec::new()) };
    }

    fn store(hook: impl Fn(&EffectContext<'_>) + Send + Sync + 'static) -> u32 {
        HOOKS.with_borrow_mut(|v| {
            v.push(Box::new(hook));
            u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
        })
    }

    /// An effect being added (`Registrar::effect`).
    #[must_use = "finish the effect with .register()"]
    pub struct EffectBuilder {
        name: String,
        spec: EffectSpec,
        every: Option<(u32, u32)>,
        on_start: Option<u32>,
        on_end: Option<u32>,
        instant: Option<u32>,
    }
    impl EffectBuilder {
        pub(crate) fn new(name: &str) -> Self {
            Self { name: name.to_owned(), spec: EffectSpec::default(), every: None, on_start: None, on_end: None, instant: None }
        }
        words::effect_words!();
        /// Runs every `ticks` ticks while someone has it (20 are a second), the first time that long after it started or was
        /// loaded.
        pub fn every(mut self, ticks: u32, hook: impl Fn(&EffectContext<'_>) + Send + Sync + 'static) -> Self {
            self.every = Some((ticks, store(hook)));
            self
        }
        /// Runs when someone gets it, not when it's given again while they have it.
        pub fn on_start(mut self, hook: impl Fn(&EffectContext<'_>) + Send + Sync + 'static) -> Self {
            self.on_start = Some(store(hook));
            self
        }
        /// Runs once when it's over, however it ended: its time, milk, a command, a mod, or their death. Not when they leave.
        pub fn on_end(mut self, hook: impl Fn(&EffectContext<'_>) + Send + Sync + 'static) -> Self {
            self.on_end = Some(store(hook));
            self
        }
        /// Makes it one that works at once, as instant health: this runs when it's given, and it doesn't last.
        pub fn instant(mut self, hook: impl Fn(&EffectContext<'_>) + Send + Sync + 'static) -> Self {
            self.instant = Some(store(hook));
            self
        }
        /// Adds the effect, `<mod id>:<name>`. Its picture is `textures/mob_effect/<name>.png` in the mod's assets.
        pub fn register(self) -> ModEffect {
            let s = self.spec;
            let parts = host::EffectParts {
                kind: match s.kind {
                    EffectKind::Beneficial => host::EffectKind::Beneficial,
                    EffectKind::Harmful => host::EffectKind::Harmful,
                    EffectKind::Neutral => host::EffectKind::Neutral,
                },
                color: s.color,
                particle: s.particle,
                sound: s.sound,
                changes: s.changes.into_iter().map(|(attribute, how, amount)| (attribute, super::attributes::how(how), amount)).collect(),
                every: self.every,
                on_start: self.on_start,
                on_end: self.on_end,
                instant: self.instant,
                text: s.name,
            };
            ModEffect(Box::leak(host::effect(&self.name, &parts).into_boxed_str()))
        }
    }

    /// A potion being added (`Registrar::potion`).
    #[must_use = "finish the potion with .register()"]
    pub struct PotionBuilder {
        name: String,
        spec: PotionSpec,
    }
    impl PotionBuilder {
        pub(crate) fn new(name: &str) -> Self {
            Self { name: name.to_owned(), spec: PotionSpec::default() }
        }
        words::potion_words!();
        /// Adds the potion, `<mod id>:<name>`: a bottle, a splash and a lingering one, and an arrow, each with its text.
        pub fn register(self) -> ModPotion {
            let full = host::potion(&self.name, &self.spec.effects, self.spec.name.as_deref());
            ModPotion(Box::leak(full.into_boxed_str()))
        }
    }

    /// What an effect's hooks get.
    pub struct EffectContext<'a>(&'a host_hooks::EffectContext);

    impl EffectContext<'_> {
        /// Who has it, to read and change: `ctx.entity().hurt("minecraft:magic", 1.0)`.
        #[must_use]
        pub fn entity(&self) -> EntityView {
            EntityView(self.0.entity())
        }
        /// Where they are (the block their feet are in).
        #[must_use]
        pub fn pos(&self) -> Pos {
            self.entity().pos()
        }
        /// Its level now, from 1; in `.on_end` the last one.
        #[must_use]
        pub fn level(&self) -> u32 {
            self.0.level()
        }
        /// The ticks it still lasts; below 0: for good. 0 in `.on_end` and `.instant`.
        #[must_use]
        pub fn ticks_left(&self) -> i32 {
            self.0.ticks_left()
        }
        /// Ends it, when the hook returns; `.on_end` comes with the entity's next tick.
        pub fn end(&self) {
            self.0.end();
        }
        /// The world they're in, to change it (applied when the hook returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
    }

    #[doc(hidden)]
    pub fn __call_effect(n: u32, ctx: &host_hooks::EffectContext) {
        let ran = HOOKS.with_borrow(|v| v.get(n as usize).map(|h| h(&EffectContext(ctx))));
        ran.unwrap_or_else(|| panic!("the server asked for effect hook {n}, which this mod never registered"));
    }
}

use gear::Gear;
use loot::{Tier, Tool};

/// Tools, armour and food (step9l.md, 8): `reg.item("ruby_pickaxe").gear(Gear::Pickaxe, Tier::Diamond).made_of("example_gems:ruby")`.
pub mod gear {
    use super::loot::{Tier, Tool};
    use super::{host, wire};

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/gear_model.rs"]
    pub(crate) mod words;
    pub use words::{Gear, GearSet, GearSpec};

    pub(crate) fn parts(s: GearSpec) -> host::GearParts {
        let kind = |g| match g {
            Gear::Pickaxe => host::GearKind::Pickaxe,
            Gear::Axe => host::GearKind::Axe,
            Gear::Shovel => host::GearKind::Shovel,
            Gear::Hoe => host::GearKind::Hoe,
            Gear::Sword => host::GearKind::Sword,
            Gear::Helmet => host::GearKind::Helmet,
            Gear::Chestplate => host::GearKind::Chestplate,
            Gear::Leggings => host::GearKind::Leggings,
            Gear::Boots => host::GearKind::Boots,
        };
        let tier = |t| match t {
            Tier::Wood => wire::Tier::Wood,
            Tier::Stone => wire::Tier::Stone,
            Tier::Iron => wire::Tier::Iron,
            Tier::Diamond => wire::Tier::Diamond,
            Tier::Netherite => wire::Tier::Netherite,
        };
        let tool = |t| match t {
            Tool::Pickaxe => wire::Tool::Pickaxe,
            Tool::Axe => wire::Tool::Axe,
            Tool::Shovel => wire::Tool::Shovel,
            Tool::Hoe => wire::Tool::Hoe,
        };
        host::GearParts {
            like: s.like.map(|(g, t)| (kind(g), tier(t))),
            also: s.also.into_iter().map(tool).collect(),
            made_of: s.made_of,
            repaired_with: s.repaired_with,
            speed: s.speed,
            attack: s.attack,
            enchantable: s.enchantable,
            protection: s.protection,
            toughness: s.toughness,
            knockback_resistance: s.steady,
            worn_texture: s.worn_texture,
            always_edible: s.always_edible,
            eaten_in: s.eaten_in,
            drunk: s.drunk,
            effects: s.effects,
            leaves: s.leaves,
        }
    }
}

/// Things that are thrown (step9l.md): `reg.item("ruby_dart").throws(|t| t.damage(4.0).on_hit(|ev| ..))`.
pub mod thrown {
    use super::happenings::{self, ProjectileHitEvent};
    use super::host;

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/throw_model.rs"]
    mod words;
    pub use words::ThrowSpec;

    /// How an item is thrown: what `.throws(|t| t..)` gets.
    #[derive(Default)]
    #[must_use]
    pub struct ThrowBuilder {
        spec: ThrowSpec,
        on_hit: Option<u32>,
    }
    impl ThrowBuilder {
        words::throw_words!();
        /// Runs after it hit something, when the tick ends: `ev.entity()` or `ev.block()`, `ev.by()`, who threw it, and `ev.projectile()`, which is
        /// gone by then, but knows where it was.
        pub fn on_hit(mut self, hook: impl Fn(&ProjectileHitEvent<'_>) + Send + Sync + 'static) -> Self {
            self.on_hit = Some(happenings::store(move |h| {
                hook(&ProjectileHitEvent(h));
                super::events::Verdict::Allow
            }));
            self
        }
        pub(crate) fn parts(self) -> host::ThrowParts {
            let s = self.spec;
            host::ThrowParts { speed: s.speed, spread: s.spread, gravity: s.gravity, damage: s.damage, sound: s.sound, on_hit: self.on_hit }
        }
    }
}

/// Extra slots to wear things in (step9k.md): `reg.item("ruby_ring")..extra_slot("ring", |w| w.modifier("minecraft:max_health", Change::Add, 4.0))`.
pub mod worn {
    use std::cell::RefCell;

    use super::attributes::Change;
    use super::events_ii::EntityView;
    use super::hooks::{Held, Pos, World};
    use super::{host, host_hooks};

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/worn_model.rs"]
    mod words;
    pub use words::{BodyPart, WornSpec};

    type WornHook = Box<dyn Fn(&WornContext<'_>) + Send + Sync>;
    type CanWearHook = Box<dyn Fn(&WornContext<'_>) -> bool + Send + Sync>;

    thread_local! {
        static HOOKS: RefCell<Vec<WornHook>> = const { RefCell::new(Vec::new()) };
        static CAN_WEAR: RefCell<Vec<CanWearHook>> = const { RefCell::new(Vec::new()) };
    }

    pub(crate) fn store(hook: impl Fn(&WornContext<'_>) + Send + Sync + 'static) -> u32 {
        HOOKS.with_borrow_mut(|v| {
            v.push(Box::new(hook));
            u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
        })
    }

    /// An extra slot being added (`Registrar::extra_slot`).
    #[must_use = "a slot is added by `.register()`"]
    pub struct SlotBuilder {
        name: String,
        parts: host::ExtraSlotParts,
    }
    impl SlotBuilder {
        pub(crate) fn new(name: &str) -> Self {
            Self { name: name.to_owned(), parts: host::ExtraSlotParts { count: 1, name: None, icon: None } }
        }
        /// How many of them a player has (1 to 8). The largest number any mod asks for counts, and the server's owner can change it.
        pub const fn count(mut self, n: u32) -> Self {
            self.parts.count = n;
            self
        }
        /// What it's called on the screen, for a slot of the mod's own. Defaults to its name in title case.
        pub fn name(mut self, display: &str) -> Self {
            self.parts.name = Some(display.to_owned());
            self
        }
        /// Its picture while empty, for a slot of the mod's own: `"example_gems:gui/socket"` for `textures/gui/socket.png`.
        pub fn icon(mut self, picture: &str) -> Self {
            self.parts.icon = Some(picture.to_owned());
            self
        }
        /// Adds the slot.
        pub fn register(self) {
            host::extra_slot(&self.name, &self.parts);
        }
    }

    /// How an item is worn: what `.extra_slot("ring", |w| w..)` gets.
    #[derive(Default)]
    #[must_use]
    pub struct WornBuilder {
        spec: WornSpec,
        every: Option<(u32, u32)>,
        put_on: Option<u32>,
        taken_off: Option<u32>,
        can_wear: Option<u32>,
    }
    impl WornBuilder {
        words::worn_words!();
        /// Runs every `ticks` ticks while it's worn (20 are a second), the first time that long after it was put on, or its player joined.
        pub fn on_tick(mut self, ticks: u32, hook: impl Fn(&WornContext<'_>) + Send + Sync + 'static) -> Self {
            self.every = Some((ticks, store(hook)));
            self
        }
        /// Runs when someone puts it on, at their next tick. Not when they join or respawn with it on.
        pub fn on_put_on(mut self, hook: impl Fn(&WornContext<'_>) + Send + Sync + 'static) -> Self {
            self.put_on = Some(store(hook));
            self
        }
        /// Runs when it comes off, at their next tick, or drops at their death. Not when they leave. The item is only to look at.
        pub fn on_taken_off(mut self, hook: impl Fn(&WornContext<'_>) + Send + Sync + 'static) -> Self {
            self.taken_off = Some(store(hook));
            self
        }
        /// Whether someone may put it on, asked each time, on the server. It changes nothing.
        pub fn can_wear(mut self, hook: impl Fn(&WornContext<'_>) -> bool + Send + Sync + 'static) -> Self {
            self.can_wear = Some(CAN_WEAR.with_borrow_mut(|v| {
                v.push(Box::new(hook));
                u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
            }));
            self
        }
        pub(crate) fn parts(self) -> host::WornParts {
            let s = self.spec;
            host::WornParts {
                keeps_on_death: s.keeps,
                only_one: s.only_one,
                glides: s.glides,
                modifiers: s.modifiers.into_iter().map(|(attribute, how, amount)| (attribute, super::attributes::how(how), amount)).collect(),
                effects: s.effects,
                on_tick: self.every,
                on_put_on: self.put_on,
                on_taken_off: self.taken_off,
                can_wear: self.can_wear,
                drawn: s.drawn.into_iter().map(|d| host::DrawnPart { part: part(d.part), at: d.at.into(), scale: d.scale, turned: d.turned.into() }).collect(),
                wings: s.wings,
            }
        }
    }

    const fn part(p: BodyPart) -> host::BodyPart {
        match p {
            BodyPart::Head => host::BodyPart::Head,
            BodyPart::Torso => host::BodyPart::Torso,
            BodyPart::RightArm => host::BodyPart::RightArm,
            BodyPart::LeftArm => host::BodyPart::LeftArm,
            BodyPart::RightLeg => host::BodyPart::RightLeg,
            BodyPart::LeftLeg => host::BodyPart::LeftLeg,
        }
    }

    /// What the hooks of something worn get.
    pub struct WornContext<'a>(&'a host_hooks::WornContext);

    impl WornContext<'_> {
        /// Who wears it, to read and change: `ctx.player().heal(1.0)`.
        #[must_use]
        pub fn player(&self) -> EntityView {
            EntityView(self.0.player())
        }
        /// The slot's name: `"ring"`, or `"example_gems:socket"` for a mod's own.
        #[must_use]
        pub fn slot(&self) -> String {
            self.0.slot()
        }
        /// Which of the slots of that name, from 0.
        #[must_use]
        pub fn number(&self) -> u32 {
            self.0.number()
        }
        /// The item, whose values (`Registrar::item_data`) can be changed while it's worn.
        #[must_use]
        pub fn item(&self) -> Held {
            Held(self.0.item())
        }
        /// Whether it's worn now: false in `.on_taken_off`, and in `on_worn_changed` for what came off.
        #[must_use]
        pub fn is_on(&self) -> bool {
            self.0.is_on()
        }
        /// Wears the item by `n` uses, when the hook returns, as using it does: Unbreaking spares some, it breaks at the end, and not in Creative.
        pub fn wear_out(&self, n: i32) {
            self.0.wear_out(n);
        }
        /// Where the player is (the block their feet are in).
        #[must_use]
        pub fn pos(&self) -> Pos {
            self.player().pos()
        }
        /// The world they're in, to change it (applied when the hook returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
    }

    /// Something a player wears (`EntityView::worn`).
    pub struct Worn {
        /// The slot's name: `"ring"`, or `"example_gems:socket"` for a mod's own.
        pub slot: String,
        /// Which of the slots of that name, from 0.
        pub number: u32,
        /// The item, whose values can be read, and changed when the hook may.
        pub item: Held,
    }

    #[doc(hidden)]
    pub fn __call_worn(n: u32, ctx: &host_hooks::WornContext) {
        let ran = HOOKS.with_borrow(|v| v.get(n as usize).map(|h| h(&WornContext(ctx))));
        ran.unwrap_or_else(|| panic!("the server asked for worn hook {n}, which this mod never registered"));
    }
    #[doc(hidden)]
    pub fn __call_can_wear(n: u32, ctx: &host_hooks::WornContext) -> bool {
        let ran = CAN_WEAR.with_borrow(|v| v.get(n as usize).map(|h| h(&WornContext(ctx))));
        ran.unwrap_or_else(|| panic!("the server asked for can_wear hook {n}, which this mod never registered"))
    }
}

/// Particles (step9g.md): `let sparkle = reg.particle("ruby_sparkle").glows().rises().register();` for
/// `assets/<mod id>/textures/particle/ruby_sparkle.png`, then `ctx.world().particles(ctx.pos(), sparkle).count(5).send()`.
pub mod particles {
    use super::{host, host_hooks};

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/particle.rs"]
    mod words;
    pub use words::{Look, ModParticle, Particle};
    use words::With;

    /// A particle being added (`Registrar::particle`).
    #[must_use = "finish the particle with .register()"]
    pub struct ParticleBuilder {
        pub(crate) name: String,
        pub(crate) look: Look,
    }

    impl ParticleBuilder {
        words::look_words!();

        /// Adds the particle, `<mod id>:<name>`.
        pub fn register(self) -> ModParticle {
            let l = self.look;
            let look = host::ParticleLook {
                size: l.size,
                lasts: l.lasts,
                gravity: l.gravity,
                glows: l.glows,
                fades: l.fades,
                tint: l.tint,
                collides: l.collides,
                always_shown: l.always_shown,
            };
            ModParticle(Box::leak(host::particle(&self.name, look).into_boxed_str()))
        }
    }

    /// Particles about to be shown (`ctx.world().particles(pos, sparkle)`): `.send()` them.
    #[must_use = "they're seen once you .send() them"]
    pub struct WorldParticles<'a> {
        pub(crate) world: &'a host_hooks::World,
        pub(crate) particle: Particle,
        pub(crate) pos: host_hooks::Pos,
        pub(crate) at: (f64, f64, f64),
        pub(crate) count: u32,
        pub(crate) spread: f32,
        pub(crate) speed: f32,
    }

    impl WorldParticles<'_> {
        /// Where in the block, from its corner (its middle until set): `.at(0.5, 1.1, 0.5)` is just above it.
        pub const fn at(mut self, x: f64, y: f64, z: f64) -> Self {
            self.at = (x, y, z);
            self
        }
        /// How many (1 until set, at most 1000).
        pub const fn count(mut self, count: u32) -> Self {
            self.count = count;
            self
        }
        /// How far around the place they are, in blocks: most within this, some a bit further.
        pub const fn spread(mut self, blocks: f32) -> Self {
            self.spread = blocks;
            self
        }
        /// How fast they fly off, any way, in blocks a tick (0 until set).
        pub const fn speed(mut self, speed: f32) -> Self {
            self.speed = speed;
            self
        }
        /// Shows them to everyone within 32 blocks (512 for `.always_shown()`), when the hook returns.
        pub fn send(self) {
            use host_hooks::ParticleWith as W;
            let with = match self.particle.with {
                With::Nothing => W::Nothing,
                With::Dust(rgb, size) => W::Dust((rgb, size)),
                With::DustFade(from, to, size) => W::DustFade((from, to, size)),
                With::Block(name) => W::Block(name),
                With::Item(name) => W::Item(name),
                With::Color(rgb) => W::Color(rgb),
            };
            self.world.send_particles(self.pos, self.at, &self.particle.name, &with, self.count, self.spread, self.speed);
        }
    }
}

/// Sounds (step9g.md): `let hum = reg.sound("polish_hum").register();` for `assets/<mod id>/sounds/polish_hum.ogg`, then
/// `ctx.world().sound(ctx.pos(), hum).play()` in a hook, or a block's own with `.sounds(BlockSounds::new().step(chime))`.
pub mod sounds {
    use super::{host, host_hooks};

    /// The same file as woven mods'.
    #[path = "../../../../mods/steel/weld_api/src/sound.rs"]
    mod words;
    pub use words::{BlockSounds, Sound, SoundKind};

    /// A sound being added (`Registrar::sound`).
    #[must_use = "finish the sound with .register()"]
    pub struct SoundBuilder {
        pub(crate) name: String,
        pub(crate) subtitle: Option<String>,
        pub(crate) range: Option<f32>,
    }

    impl SoundBuilder {
        /// What players with subtitles on read when it plays ("Polisher hums"). A `subtitles.<mod>.<name>` in the mod's
        /// language files wins.
        pub fn subtitle(mut self, text: &str) -> Self {
            self.subtitle = Some(text.to_owned());
            self
        }
        /// How far it's heard, in blocks, however loud it's played. Without it: 16, further when louder.
        pub const fn range(mut self, blocks: f32) -> Self {
            self.range = Some(blocks);
            self
        }
        /// Adds the sound, `<mod id>:<name>`.
        pub fn register(self) -> Sound {
            Sound(Box::leak(host::sound(&self.name, self.subtitle.as_deref(), self.range).into_boxed_str()))
        }
    }

    pub(crate) fn wire(s: BlockSounds) -> host::BlockSounds {
        let [break_, step, place, hit, fall] = s.sounds;
        host::BlockSounds { like: s.like, break_, step, place, hit, fall, volume: s.volume, pitch: s.pitch }
    }

    /// A sound about to be played in the world (`ctx.world().sound(pos, hum)`): `.play()` it.
    #[must_use = "it's heard once you .play() it"]
    pub struct WorldSound<'a> {
        pub(crate) world: &'a host_hooks::World,
        pub(crate) sound: String,
        pub(crate) pos: host_hooks::Pos,
        pub(crate) kind: SoundKind,
        pub(crate) volume: f32,
        pub(crate) pitch: f32,
    }

    impl WorldSound<'_> {
        /// How loud (1.0 until set). Above 1.0 it's heard from further away.
        pub const fn volume(mut self, volume: f32) -> Self {
            self.volume = volume;
            self
        }
        /// How high, 0.5 to 2.0 (1.0 until set).
        pub const fn pitch(mut self, pitch: f32) -> Self {
            self.pitch = pitch;
            self
        }
        /// Its volume slider (`Blocks` until set).
        pub const fn kind(mut self, kind: SoundKind) -> Self {
            self.kind = kind;
            self
        }
        /// Plays it for everyone near, when the hook returns.
        pub fn play(self) {
            use host_hooks::SoundKind as W;
            let kind = match self.kind {
                SoundKind::Master => W::Master,
                SoundKind::Music => W::Music,
                SoundKind::Records => W::Records,
                SoundKind::Weather => W::Weather,
                SoundKind::Blocks => W::Blocks,
                SoundKind::Hostile => W::Hostile,
                SoundKind::Neutral => W::Neutral,
                SoundKind::Players => W::Players,
                SoundKind::Ambient => W::Ambient,
                SoundKind::Voice => W::Voice,
                SoundKind::Ui => W::Ui,
            };
            self.world.play_sound(self.pos, &self.sound, kind, self.volume, self.pitch);
        }
    }
}

/// Settings' values (the same file as woven mods').
#[path = "../../../mods/steel/weld_api/src/setting.rs"]
mod setting;

/// A mod's settings (step9e.md): `reg.setting("sense_radius", 8).range(1, 16).help("..").register()`, then
/// `radius.get()` in any hook. Weld keeps them in `config/weld/<mod id>.toml`.
pub mod settings {
    use std::cell::RefCell;

    use super::events_ii::ServerEvent;
    use super::setting::{Bounds, Check, Keep, Kept, Number, SettingValue};
    use super::{host, host_hooks};

    pub use super::setting::Setting;

    type ChangeHook = Box<dyn Fn(&ServerEvent<'_>) + Send + Sync>;

    struct Declared {
        number: u32,
        keep: Box<dyn Keep>,
        /// The server was told it's read while registering.
        told: bool,
    }

    thread_local! {
        static DECLARED: RefCell<Vec<Declared>> = const { RefCell::new(Vec::new()) };
        static CHANGED: RefCell<Vec<ChangeHook>> = const { RefCell::new(Vec::new()) };
    }

    /// A setting being declared; see `Registrar::setting`.
    #[must_use = "finish the setting with .register()"]
    pub struct SettingBuilder<T: 'static> {
        inner: host::SettingBuilder,
        /// The default as JSON, or why it can't be.
        default: Result<serde_json::Value, String>,
        setting: Setting<T>,
        check: Option<Check<T>>,
    }

    impl<T: SettingValue> SettingBuilder<T> {
        pub(crate) fn new(name: &str, default: T) -> Self {
            let encoded = super::setting::encode(&default);
            let text = encoded.as_ref().map_or_else(|_| "null".to_owned(), ToString::to_string);
            Self { inner: host::SettingBuilder::new(name, &text), default: encoded, setting: Setting::new(default), check: None }
        }

        /// The comment above it in the file.
        pub fn help(self, text: &str) -> Self {
            self.inner.help(text);
            self
        }

        /// The smallest and largest value allowed.
        pub fn range(self, min: T, max: T) -> Self
        where
            T: Number,
        {
            match T::bounds(min, max) {
                Bounds::Whole(min, max) => self.inner.int_range(min, max),
                Bounds::Decimal(min, max) => self.inner.float_range(min, max),
            }
            self
        }

        /// Any other rule for the value: `Err` says why not. It can't look at other settings (values that belong
        /// together go in one struct).
        pub fn check(mut self, rule: impl Fn(&T) -> Result<(), String> + Send + Sync + 'static) -> Self {
            self.check = Some(Box::new(rule));
            self
        }

        /// Sends it to the mod's client part. Players can read it there: not for secrets.
        pub fn synced(self) -> Self {
            self.inner.synced();
            self
        }

        /// A change waits for the next start: for a setting read once after registering (`on_server_started`). One
        /// read in `register` waits by itself.
        pub fn needs_restart(self) -> Self {
            self.inner.needs_restart();
            self
        }

        /// Runs after a change while the server runs, with the new value.
        pub fn on_change(self, hook: impl Fn(&ServerEvent<'_>, T) + Send + Sync + 'static) -> Self {
            let setting = self.setting;
            let n = CHANGED.with_borrow_mut(|v| {
                v.push(Box::new(move |ev: &ServerEvent<'_>| hook(ev, setting.get())));
                u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
            });
            self.inner.on_change(n);
            self
        }

        /// Reads it from the mod's file. The handle works from now on.
        pub fn register(self) -> Setting<T> {
            let (number, value) = self.inner.register();
            match self.default {
                Ok(default) => {
                    let kept = Kept { setting: self.setting, default, check: self.check };
                    host::setting_checked(number, kept.set(&value).as_deref().map_err(String::as_str));
                    DECLARED.with_borrow_mut(|v| v.push(Declared { number, keep: Box::new(kept), told: false }));
                }
                Err(why) => host::setting_checked(number, Err(&why)),
            }
            self.setting
        }
    }

    impl SettingBuilder<String> {
        /// The texts allowed.
        pub fn one_of<S: Into<String>>(self, values: impl IntoIterator<Item = S>) -> Self {
            let values: Vec<String> = values.into_iter().map(Into::into).collect();
            self.inner.one_of(&values);
            self
        }
    }

    /// Runs a part of registration, then tells the server which settings it read.
    #[doc(hidden)]
    pub fn __registering(f: impl FnOnce()) {
        let registering = super::setting::Registering::start();
        f();
        drop(registering);
        DECLARED.with_borrow_mut(|v| {
            for d in v.iter_mut().filter(|d| !d.told && d.keep.read_at_start()) {
                host::setting_read(d.number);
                d.told = true;
            }
        });
    }

    #[doc(hidden)]
    pub fn __apply(values: &[(u32, String, bool)]) -> Vec<Result<String, String>> {
        DECLARED.with_borrow(|v| {
            let each = |n: u32, f: &dyn Fn(&dyn Keep) -> Result<String, String>| match v.iter().find(|d| d.number == n) {
                Some(d) => f(&*d.keep),
                None => Err(format!("the mod has no setting number {n}")),
            };
            let read: Vec<_> = values.iter().map(|(n, value, _)| each(*n, &|k| k.check(value))).collect();
            if read.iter().all(Result::is_ok) {
                for (n, value, _) in values.iter().filter(|(_, _, take)| *take) {
                    let _ = each(*n, &|k| k.set(value)); // it just passed the same check
                }
            }
            read
        })
    }

    #[doc(hidden)]
    pub fn __call_changed(n: u32, ev: &host_hooks::ServerEvent) {
        CHANGED.with_borrow(|v| match v.get(n as usize) {
            Some(hook) => hook(&ServerEvent::__new(ev)),
            None => panic!("the server asked for setting change handler {n}, which this mod never registered"),
        });
    }
}

/// A mod's own state: `static COUNT: ModState<u32> = ModState::new(0);` (the same file as woven mods').
#[path = "../../../mods/steel/weld_api/src/state.rs"]
pub mod state;

/// Block hooks: what they get and answer, and the `World` they change. The same names and methods as woven
/// mods' (`weld_api/src/hooks.rs`); here each call asks the server.
pub mod hooks {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::rc::Rc;
    use std::sync::OnceLock;

    use super::host_hooks as host;

    /// What an `on_used` hook decided.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Used {
        /// Done: the base behaviour and the held item's use don't run.
        Handled,
        /// Not handled: the base behaviour runs.
        Pass,
    }

    /// What an `on_drops` hook decided.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Drops {
        /// The block's declared drops (`.drops(..)`).
        Default,
        /// These instead: item keys and counts.
        Items(Vec<(String, i32)>),
    }

    impl Drops {
        /// These items instead of the declared drops: `Drops::items([("minecraft:coal", 2)])`.
        pub fn items<'s>(list: impl IntoIterator<Item = (&'s str, i32)>) -> Self {
            Self::Items(list.into_iter().map(|(k, n)| (k.to_owned(), n)).collect())
        }
    }

    /// A block position.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct Pos {
        pub x: i32,
        pub y: i32,
        pub z: i32,
    }

    /// A side of a block.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Face {
        Down,
        Up,
        North,
        South,
        West,
        East,
    }

    /// Which hand.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Hand {
        Main,
        Off,
    }

    /// An item stack a hook looks at.
    pub struct Held(pub(crate) host::HeldItem);

    impl Held {
        /// The item's key, as "minecraft:stick"; "minecraft:air" for an empty hand.
        #[must_use]
        pub fn item(&self) -> String {
            self.0.item()
        }
        /// Whether it's this item.
        #[must_use]
        pub fn is(&self, item: &str) -> bool {
            self.0.item() == item
        }
        /// Whether the hand is empty.
        #[must_use]
        pub fn is_empty(&self) -> bool {
            self.0.is_empty()
        }
        /// How many.
        #[must_use]
        pub fn count(&self) -> i32 {
            self.0.count()
        }
        /// An enchantment's level (0 without it).
        #[must_use]
        pub fn enchantment(&self, id: &str) -> i32 {
            self.0.enchantment(id)
        }
        /// Whether the item is in this item tag.
        #[must_use]
        pub fn in_tag(&self, tag: &str) -> bool {
            self.0.in_tag(tag)
        }
        /// What's in it, for a bag (`ItemBuilder::keeps`) or a filled crate (`keeps_items_when_broken`): each slot with something in it.
        #[must_use]
        pub fn kept(&self) -> Vec<(String, Self)> {
            self.0.kept().into_iter().map(|(slot, held)| (slot, Self(held))).collect()
        }
    }

    /// A block state a hook looks at.
    pub struct State {
        /// Its number while the server runs, and the server's own handle: each only once it's needed, since asking costs more than most
        /// hooks do.
        number: OnceLock<u32>,
        handle: OnceLock<host::BlockState>,
    }

    // A handler may keep one, as it may in a woven mod.
    const _: () = {
        const fn kept_by_a_handler<T: Send + Sync>() {}
        kept_by_a_handler::<State>();
    };

    /// What a state is: its block, and each property with its value.
    type About = Rc<(String, Vec<(String, String)>)>;

    thread_local! {
        /// By the state's number, which stands for the same as long as the server runs.
        static ABOUT: RefCell<BTreeMap<u32, About>> = RefCell::default();
    }
    const MOST_ABOUT: usize = 4096;

    impl From<host::BlockState> for State {
        fn from(handle: host::BlockState) -> Self {
            Self { number: OnceLock::new(), handle: handle.into() }
        }
    }

    impl State {
        pub(crate) fn numbered(number: u32) -> Self {
            Self { number: number.into(), handle: OnceLock::new() }
        }
        /// At least one of the two is there from the start.
        pub(crate) fn handle(&self) -> &host::BlockState {
            self.handle.get_or_init(|| host::state_numbered(*self.number.get().expect("a state has a number or a handle")))
        }
        fn into_handle(self) -> host::BlockState {
            self.handle();
            self.handle.into_inner().expect("just taken")
        }
        fn about(&self) -> About {
            let number = *self.number.get_or_init(|| self.handle().number());
            ABOUT.with_borrow_mut(|known| {
                if known.len() >= MOST_ABOUT && !known.contains_key(&number) {
                    known.clear();
                }
                Rc::clone(known.entry(number).or_insert_with(|| Rc::new(host::state_about(number))))
            })
        }

        /// A block's default state: `State::of("minecraft:redstone_lamp")`. `None` if there's no such block.
        #[must_use]
        pub fn of(block: &str) -> Option<Self> {
            host::state_of(block).map(Self::from)
        }
        /// This state with one property changed: `state.with("lit", "true")`. `None` if the block has no
        /// such property or value.
        #[must_use]
        pub fn with(&self, property: &str, value: &str) -> Option<Self> {
            self.handle().with_property(property, value).map(Self::from)
        }
        /// The block's key, as "example_gems:ruby_lamp".
        #[must_use]
        pub fn block(&self) -> String {
            self.about().0.clone()
        }
        /// Whether it's this block.
        #[must_use]
        pub fn is(&self, block: &str) -> bool {
            self.about().0 == block
        }
        /// A property's value ("true", "north", ...), if the block has it.
        #[must_use]
        pub fn property(&self, name: &str) -> Option<String> {
            self.about().1.iter().find(|(property, _)| property == name).map(|(_, value)| value.clone())
        }
        /// Whether the block is in this tag, `"minecraft:logs"` (a `#` in front is fine).
        #[must_use]
        pub fn in_tag(&self, tag: &str) -> bool {
            self.handle().in_tag(tag)
        }
    }

    /// The world as a hook that may change it sees it (`ctx.world()`). Reads are immediate; changes are
    /// applied once the hook returns, in order (so reads in the same call don't see them).
    pub struct World(pub(crate) host::World);

    impl World {
        /// The block at a position.
        #[must_use]
        pub fn block_at(&self, at: Pos) -> State {
            State::from(self.0.block_at(host_pos(at)))
        }
        /// Sets the block at `pos` (with block updates).
        pub fn set_block(&self, at: Pos, state: State) {
            self.0.set_block(host_pos(at), state.handle());
        }
        /// Asks for a scheduled tick of this hook's block at `pos` in `delay_ticks` ticks.
        pub fn schedule_tick(&self, at: Pos, delay_ticks: i32) {
            self.0.schedule_tick(host_pos(at), delay_ticks);
        }
        /// Drops items at `pos`, as a broken block does: `world.drop_items(pos, [("minecraft:coal", 2)])`.
        pub fn drop_items<'s>(&self, at: Pos, items: impl IntoIterator<Item = (&'s str, i32)>) {
            let list: Vec<(String, i32)> = items.into_iter().map(|(k, n)| (k.to_owned(), n)).collect();
            self.0.drop_items(host_pos(at), &list);
        }
        /// Drops an item with its values: `world.drop_item(pos, Item::new("gems:wand").with(&charge, 100))`.
        pub fn drop_item(&self, at: Pos, item: crate::Item) {
            self.0.drop_item(host_pos(at), &item.0);
        }
        /// Puts a new mob at a block, when the hook returns: `world.spawn(golem, pos)`, `world.spawn("minecraft:pig", pos)`. Any that
        /// `/summon` can make; a monster not in Peaceful.
        pub fn spawn(&self, kind: impl AsRef<str>, pos: Pos) {
            self.0.spawn(kind.as_ref(), host_pos(pos));
        }
        /// Rolls a loot table and drops what it gives at `pos`: `world.drop_loot(pos, "ruby:chests/shrine")`. Any table that
        /// isn't a block's, vanilla's or a mod's; an unknown one is skipped with an error in the log.
        pub fn drop_loot(&self, at: Pos, table: &str) {
            self.0.drop_loot(host_pos(at), table);
        }
        /// Moves up to `n` items from the block at `from` to the one at `to`, as a hopper would: vanilla's containers and
        /// mods', each by its own rules for what goes in and out. Only `item`, or anything for `None`:
        /// `world.move_items(chest, ctx.pos(), "minecraft:coal", 1)`. Nothing moves where there's no container.
        pub fn move_items<'s>(&self, from: Pos, to: Pos, item: impl Into<Option<&'s str>>, n: i32) {
            self.0.move_items(host_pos(from), host_pos(to), item.into(), n);
        }
        /// An entity (a player too), by its id (`EntityView::uuid`), to read or change; `None` when it's gone.
        #[must_use]
        pub fn entity(&self, id: &str) -> Option<super::events_ii::EntityView> {
            super::host_hooks::find_entity(id).map(super::events_ii::EntityView)
        }
        /// A sound at a block, for everyone near: `ctx.world().sound(ctx.pos(), hum).volume(0.5).play()`. The mod's own
        /// (`Registrar::sound`) or a name, "minecraft:block.anvil.land".
        pub fn sound(&self, at: Pos, sound: impl AsRef<str>) -> super::sounds::WorldSound<'_> {
            super::sounds::WorldSound {
                world: &self.0,
                sound: sound.as_ref().to_owned(),
                pos: host_pos(at),
                kind: super::sounds::SoundKind::default(),
                volume: 1.0,
                pitch: 1.0,
            }
        }
        /// Particles at a block, for everyone near: `ctx.world().particles(ctx.pos(), sparkle).count(5).spread(0.5).send()`. The
        /// mod's own (`Registrar::particle`), a name such as "minecraft:heart", or a `Particle::dust(0xE0115F, 1.0)`.
        pub fn particles(&self, at: Pos, particle: impl Into<super::particles::Particle>) -> super::particles::WorldParticles<'_> {
            super::particles::WorldParticles {
                world: &self.0,
                particle: particle.into(),
                pos: host_pos(at),
                at: (0.5, 0.5, 0.5),
                count: 1,
                spread: 0.0,
                speed: 0.0,
            }
        }
        /// The number `name` of the block at `pos` (its own `.number` or progress bar), any mod's; `None` when it keeps
        /// none of that name.
        #[must_use]
        pub fn number(&self, at: Pos, name: &str) -> Option<i32> {
            self.0.number(host_pos(at), name)
        }
        /// Moves up to `n` of the number `name` (energy, a fluid) from one block to another, both keeping a number of that
        /// name: as much as the first has and the other's max allows.
        pub fn move_number(&self, from: Pos, to: Pos, name: &str, n: i32) {
            self.0.move_number(host_pos(from), host_pos(to), name, n);
        }
    }

    pub(crate) const fn pos(p: host::Pos) -> Pos {
        Pos { x: p.x, y: p.y, z: p.z }
    }
    pub(crate) const fn host_pos(p: Pos) -> host::Pos {
        host::Pos { x: p.x, y: p.y, z: p.z }
    }

    /// What an item becomes in a furnace (`ctx.cooked`): the item, how many, and in how many ticks.
    pub use host::Cooked;

    /// The slots and numbers a block keeps, by name (`ctx.kept()`; a screen's `MenuContext` has the same calls). A name it
    /// doesn't have fails the hook.
    pub struct Kept(pub(crate) host::Kept);

    impl Kept {
        /// What's in a slot.
        #[must_use]
        pub fn item(&self, slot: &str) -> Held {
            Held(self.0.item(slot))
        }
        /// How many items are in a slot.
        #[must_use]
        pub fn count(&self, slot: &str) -> i32 {
            self.0.count(slot)
        }
        /// Removes up to `n` items from a slot; returns how many were removed (they're gone).
        pub fn remove(&self, slot: &str, n: i32) -> i32 {
            self.0.remove(slot, n)
        }
        /// Puts up to `n` of `item` in a slot; returns how many didn't fit.
        pub fn insert(&self, slot: &str, item: &str, n: i32) -> i32 {
            self.0.insert(slot, item, n)
        }
        /// Puts an item with its values in a slot; returns how many didn't fit.
        pub fn insert_item(&self, slot: &str, item: crate::Item) -> i32 {
            self.0.insert_item(slot, &item.0)
        }
        /// Sets a value of the item in a slot, at once; read it with `charge.get(&ctx.item("wand"))`.
        pub fn set_value<T: serde::Serialize + serde::de::DeserializeOwned>(&self, slot: &str, data: &crate::saved::ItemData<T>, value: T) {
            if let Some(bytes) = data.bytes(&value) {
                self.0.set_item_data(slot, data.key(), Some(&bytes));
            }
        }
        /// Removes one.
        pub fn remove_value<T: serde::Serialize + serde::de::DeserializeOwned>(&self, slot: &str, data: &crate::saved::ItemData<T>) {
            self.0.set_item_data(slot, data.key(), None);
        }
        /// Moves `n` items from one slot to another, all or nothing.
        pub fn move_items(&self, from: &str, to: &str, n: i32) -> bool {
            self.0.move_items(from, to, n)
        }
        /// Turns `n` items of one slot into `m` of `item` in another, both or neither: `false` (and nothing changed)
        /// when `from` has fewer than `n` or `to` has no room for `m`. The one call a machine needs per product.
        pub fn convert(&self, from: &str, n: i32, to: &str, item: &str, m: i32) -> bool {
            self.0.convert(from, n, to, item, m)
        }
        /// A number's value (a progress bar's, or one of `.number`).
        #[must_use]
        pub fn data(&self, name: &str) -> i32 {
            self.0.data(name)
        }
        /// Sets a number (kept within 0 and its max).
        pub fn set_data(&self, name: &str, value: i32) {
            self.0.set_data(name, value);
        }
        /// No more `on_block_tick` until something else changes a slot or number, the block is used, a neighbour
        /// changes, a screen of it opens or closes, or its chunk loads again. What this very call changes doesn't count.
        pub fn sleep(&self) {
            self.0.sleep();
        }
        /// As `sleep`, but the next `on_block_tick` comes in `ticks` ticks at the latest: `sleep_for(20)` works once a
        /// second.
        pub fn sleep_for(&self, ticks: i32) {
            self.0.sleep_for(ticks);
        }
        /// How many players have its screen open now.
        #[must_use]
        pub fn viewers(&self) -> i32 {
            self.0.viewers()
        }
        /// What comparators read from now on, 0 to 15; `None`: how full it is, as a chest (that's also the default).
        pub fn set_signal(&self, signal: Option<i32>) {
            self.0.set_signal(signal);
        }
        /// Sends `data` on `channel` to the mod's client part of every player who has the block's screen open, when the
        /// hook is done.
        pub fn send_to_viewers(&self, channel: &str, data: &[u8]) {
            self.0.send_to_viewers(channel, data);
        }
        /// The names of a grid's slots, "items.0" and on. The other calls take the grid's own name too, for all its slots.
        #[must_use]
        pub fn slots(&self, group: &str) -> Vec<String> {
            self.0.slots(group)
        }
        /// What the item in a slot becomes in a furnace, by the server's recipes (mods' and data packs' too): `how` is
        /// "smelting", "blasting", "smoking" or "campfire_cooking".
        #[must_use]
        pub fn cooked(&self, how: &str, slot: &str) -> Option<Cooked> {
            self.0.cooked(how, slot)
        }
        /// The kind's recipe (`Registrar::recipe_kind`) that fits what's in these slots; a grid's name is all its slots. Every full slot is used by
        /// one of its ingredients. One that needs a tool isn't found: see `recipe_with_tool`.
        #[must_use]
        pub fn recipe(&self, kind: crate::recipe_kinds::ModRecipeKind, slots: &[&str]) -> Option<crate::recipe_kinds::KindRecipe> {
            let slots: Vec<String> = slots.iter().map(|s| (*s).to_owned()).collect();
            self.0.recipe(kind.key(), &slots, None).map(|r| crate::recipe_kinds::found(r, slots))
        }
        /// As `recipe`, also one that needs this tool: `ctx.held()`, or a slot's `ctx.item("tool")`.
        #[must_use]
        pub fn recipe_with_tool(&self, kind: crate::recipe_kinds::ModRecipeKind, slots: &[&str], tool: &crate::hooks::Held) -> Option<crate::recipe_kinds::KindRecipe> {
            let slots: Vec<String> = slots.iter().map(|s| (*s).to_owned()).collect();
            self.0.recipe(kind.key(), &slots, Some(&tool.0)).map(|r| crate::recipe_kinds::found(r, slots))
        }
        /// Makes a recipe once: takes its ingredients (an empty bucket stays) and puts its results in `to`, by their chances. All or nothing:
        /// `false` when the slots changed or `to` hasn't room for every result.
        pub fn craft(&self, recipe: &crate::recipe_kinds::KindRecipe, to: &str) -> bool {
            self.0.craft(&recipe.id, &recipe.slots, to)
        }
        /// How long the item in a slot burns as fuel, in ticks; 0 when it's none.
        #[must_use]
        pub fn fuel_ticks(&self, slot: &str) -> i32 {
            self.0.fuel_ticks(slot)
        }
    }

    /// What `on_block_tick` gets: the block's slots and numbers (the calls of `ctx.kept()`, straight on the context), and
    /// the world. Runs every tick while the block is awake, with or without players near its screen.
    pub struct BlockContext<'a> {
        ctx: &'a host::BlockContext,
        kept: Kept,
        at: Pos,
        state: u32,
    }

    impl std::ops::Deref for BlockContext<'_> {
        type Target = Kept;
        fn deref(&self) -> &Kept {
            &self.kept
        }
    }

    impl BlockContext<'_> {
        /// Where the block is.
        #[must_use]
        pub fn pos(&self) -> Pos {
            self.at
        }
        /// Its state.
        #[must_use]
        pub fn state(&self) -> State {
            State::numbered(self.state)
        }
        /// The block at another position.
        #[must_use]
        pub fn block_at(&self, at: Pos) -> State {
            State::from(self.ctx.block_at(host_pos(at)))
        }
        /// The world, to change it (applied when the hook returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.ctx.world())
        }
    }

    /// What an `on_used` hook gets.
    pub struct UseContext<'a>(&'a host::UseContext);

    impl UseContext<'_> {
        /// The player as an entity, to read and change: `ctx.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
        #[must_use]
        pub fn player(&self) -> crate::events_ii::EntityView {
            crate::events_ii::EntityView::player(self.player_id())
        }
        /// The items and numbers the block keeps (`.keeps`, `.slot`, `.number`); none for a block that keeps nothing.
        #[must_use]
        pub fn kept(&self) -> Option<Kept> {
            self.0.kept().map(Kept)
        }
        /// Moves up to `n` of the items in the player's hand used into a slot, as they are (enchantments and all), as far as
        /// the slot accepts them; returns how many moved. In creative mode the hand keeps them.
        pub fn put_held(&self, slot: &str, n: i32) -> i32 {
            self.0.put_held(slot, n)
        }
        /// Moves up to `n` items from a slot to the player, as they are, as far as they fit; returns how many moved.
        pub fn give(&self, slot: &str, n: i32) -> i32 {
            self.0.give(slot, n)
        }
        /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
        pub fn play_sound(&self, sound: impl AsRef<str>) {
            super::host_hooks::play_sound_to(&self.player_id(), sound.as_ref());
        }
        /// Sends `data` to the mod's client part in this player's game, on `channel` (when the hook returns);
        /// dropped for a player whose game doesn't run it (`has_client_code`).
        pub fn send_to_client(&self, channel: &str, data: &[u8]) {
            self.0.send_to_client(channel, data);
        }
        /// Whether the mod's client code runs in this player's game: they have Weld Client and it hasn't been
        /// switched off. Without it the mod still works, without its client extras.
        #[must_use]
        pub fn has_client_code(&self) -> bool {
            self.0.has_client_code()
        }
        /// The player's HUD: the mod's elements (`Registrar::hud`).
        #[must_use]
        pub fn hud(&self) -> super::hud::Hud<'_> {
            super::hud::Hud(self.0)
        }
        /// The player's name.
        #[must_use]
        pub fn player_name(&self) -> String {
            self.0.player_name()
        }
        /// The player's id (a UUID).
        #[must_use]
        pub fn player_id(&self) -> String {
            self.0.player_id()
        }
        /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
        #[must_use]
        pub fn allowed(&self, permission: &crate::permissions::Permission) -> bool {
            permission.allows(&self.player_id())
        }
        /// The hand used (the hook runs once per hand, main hand first).
        #[must_use]
        pub fn hand(&self) -> Hand {
            match self.0.hand() {
                host::Hand::Main => Hand::Main,
                host::Hand::Off => Hand::Off,
            }
        }
        /// What's in that hand.
        #[must_use]
        pub fn held(&self) -> Held {
            Held(self.0.held())
        }
        /// Where the block is.
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// The block's state.
        #[must_use]
        pub fn state(&self) -> State {
            State::from(self.0.state())
        }
        /// Whether the upper half of a two-high block was clicked; `pos` and `state` are the lower half's.
        #[must_use]
        pub fn clicked_upper(&self) -> bool {
            self.0.clicked_upper()
        }
        /// The side clicked.
        #[must_use]
        pub fn face(&self) -> Face {
            match self.0.face() {
                host::Face::Down => Face::Down,
                host::Face::Up => Face::Up,
                host::Face::North => Face::North,
                host::Face::South => Face::South,
                host::Face::West => Face::West,
                host::Face::East => Face::East,
            }
        }
        /// The block at another position.
        #[must_use]
        pub fn block_at(&self, at: Pos) -> State {
            State::from(self.0.block_at(host_pos(at)))
        }
        /// Sends the player a line in chat (when the hook returns).
        pub fn tell_player(&self, message: &str) {
            self.0.tell_player(message);
        }
        /// The world, to change it (applied when the hook returns; after the base if it answers `Pass`).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
        /// Opens one of the mod's screens from this block, when the hook returns. False when it can't: the
        /// player has no Weld Client, or the screen didn't register.
        pub fn open_menu(&self, menu: super::menus::ModMenu, title: &str) -> bool {
            self.0.open_menu(menu.0, title)
        }
    }

    /// What an `on_placed` hook gets: the block's state changed (placed, or changed while staying this block).
    pub struct PlacedContext<'a>(&'a host::PlacedContext);

    impl PlacedContext<'_> {
        /// Where the block is.
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// Its state now.
        #[must_use]
        pub fn state(&self) -> State {
            State::from(self.0.state())
        }
        /// The state before: another block when it was just placed, this one when only its state changed.
        #[must_use]
        pub fn old_state(&self) -> State {
            State::from(self.0.old_state())
        }
        /// Whether a piston moved it here.
        #[must_use]
        pub fn moved_by_piston(&self) -> bool {
            self.0.moved_by_piston()
        }
        /// The block at another position.
        #[must_use]
        pub fn block_at(&self, at: Pos) -> State {
            State::from(self.0.block_at(host_pos(at)))
        }
        /// The world, to change it (applied when the hook returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
    }

    /// What an `on_neighbor_changed` hook gets: a neighbouring block changed.
    pub struct NeighborContext<'a>(&'a host::NeighborContext);

    impl NeighborContext<'_> {
        /// The items and numbers the block keeps (`.keeps`, `.slot`, `.number`); none for a block that keeps nothing.
        #[must_use]
        pub fn kept(&self) -> Option<Kept> {
            self.0.kept().map(Kept)
        }
        /// Where the block is.
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// Its state.
        #[must_use]
        pub fn state(&self) -> State {
            State::from(self.0.state())
        }
        /// The block that caused the update, as "minecraft:redstone_wire".
        #[must_use]
        pub fn from_block(&self) -> String {
            self.0.from_block()
        }
        /// The block at another position.
        #[must_use]
        pub fn block_at(&self, at: Pos) -> State {
            State::from(self.0.block_at(host_pos(at)))
        }
        /// The world, to change it (applied when the hook returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.0.world())
        }
    }

    /// What `on_scheduled_tick` and `on_random_tick` hooks get.
    pub struct TickContext<'a> {
        ctx: &'a host::TickContext,
        at: Pos,
        state: u32,
    }

    impl TickContext<'_> {
        /// The items and numbers the block keeps (`.keeps`, `.slot`, `.number`); none for a block that keeps nothing.
        #[must_use]
        pub fn kept(&self) -> Option<Kept> {
            self.ctx.kept().map(Kept)
        }
        /// Where the block is.
        #[must_use]
        pub fn pos(&self) -> Pos {
            self.at
        }
        /// Its state.
        #[must_use]
        pub fn state(&self) -> State {
            State::numbered(self.state)
        }
        /// The block at another position.
        #[must_use]
        pub fn block_at(&self, at: Pos) -> State {
            State::from(self.ctx.block_at(host_pos(at)))
        }
        /// The world, to change it (applied when the hook returns).
        #[must_use]
        pub fn world(&self) -> World {
            World(self.ctx.world())
        }
    }

    /// What an `on_drops` hook gets.
    pub struct DropsContext<'a>(&'a host::DropsContext);

    /// What a `placed_as` hook gets: a block of the mod's about to be placed.
    pub struct PlacingContext<'a>(&'a host::PlacingContext);

    impl PlacingContext<'_> {
        /// Where it goes.
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// The state it would be placed in.
        #[must_use]
        pub fn state(&self) -> State {
            State::from(self.0.state())
        }
        /// The side of the other block that was clicked: `Up` when it goes on top of one.
        #[must_use]
        pub fn face(&self) -> Face {
            match self.0.face() {
                host::Face::Down => Face::Down,
                host::Face::Up => Face::Up,
                host::Face::North => Face::North,
                host::Face::South => Face::South,
                host::Face::West => Face::West,
                host::Face::East => Face::East,
            }
        }
        /// The spot clicked, from the corner of where the block goes: 0 to 1 to the east, up and to the south.
        #[must_use]
        pub fn spot(&self) -> [f64; 3] {
            self.0.spot().into()
        }
        /// Whether the player sneaks.
        #[must_use]
        pub fn sneaking(&self) -> bool {
            self.0.sneaking()
        }
        /// The player's id, or none when a machine places it.
        #[must_use]
        pub fn player_id(&self) -> Option<String> {
            self.0.player_id()
        }
        /// The block at a position.
        #[must_use]
        pub fn block_at(&self, at: Pos) -> State {
            State::from(self.0.block_at(host_pos(at)))
        }
    }

    impl DropsContext<'_> {
        /// The tool (an empty hand when the block wasn't broken by a player).
        #[must_use]
        pub fn tool(&self) -> Held {
            Held(self.0.tool())
        }
        /// The explosion's radius, when an explosion broke it.
        #[must_use]
        pub fn explosion(&self) -> Option<f32> {
            self.0.explosion()
        }
        /// Where the block is.
        #[must_use]
        pub fn pos(&self) -> Pos {
            pos(self.0.pos())
        }
        /// The state being broken.
        #[must_use]
        pub fn state(&self) -> State {
            State::from(self.0.state())
        }
        /// The block at another position.
        #[must_use]
        pub fn block_at(&self, at: Pos) -> State {
            State::from(self.0.block_at(host_pos(at)))
        }
    }

    type UsedHook = Box<dyn Fn(&UseContext<'_>) -> Used + Send + Sync>;
    type PlacedAsHook = Box<dyn Fn(&PlacingContext<'_>) -> Option<State> + Send + Sync>;
    type DropsHook = Box<dyn Fn(&DropsContext<'_>) -> Drops + Send + Sync>;
    type PlacedHook = Box<dyn Fn(&PlacedContext<'_>) + Send + Sync>;
    type NeighborHook = Box<dyn Fn(&NeighborContext<'_>) + Send + Sync>;
    type TickHook = Box<dyn Fn(&TickContext<'_>) + Send + Sync>;
    type BlockTickHook = Box<dyn Fn(&BlockContext<'_>) + Send + Sync>;

    thread_local! {
        /// The mod's hooks, by number (the server keeps only the number).
        static USED: RefCell<Vec<UsedHook>> = const { RefCell::new(Vec::new()) };
        static PLACED_AS: RefCell<Vec<PlacedAsHook>> = const { RefCell::new(Vec::new()) };
        static DROPS: RefCell<Vec<DropsHook>> = const { RefCell::new(Vec::new()) };
        static PLACED: RefCell<Vec<PlacedHook>> = const { RefCell::new(Vec::new()) };
        static NEIGHBOR: RefCell<Vec<NeighborHook>> = const { RefCell::new(Vec::new()) };
        static SCHEDULED: RefCell<Vec<TickHook>> = const { RefCell::new(Vec::new()) };
        static RANDOM: RefCell<Vec<TickHook>> = const { RefCell::new(Vec::new()) };
        static BLOCK: RefCell<Vec<BlockTickHook>> = const { RefCell::new(Vec::new()) };
    }

    /// Adds a hook to its list, returning its number.
    fn add<H>(list: &'static std::thread::LocalKey<RefCell<Vec<H>>>, hook: H) -> u32 {
        list.with_borrow_mut(|v| {
            v.push(hook);
            u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
        })
    }

    pub(super) fn add_placed(hook: PlacedHook) -> u32 {
        add(&PLACED, hook)
    }
    pub(super) fn add_neighbor_changed(hook: NeighborHook) -> u32 {
        add(&NEIGHBOR, hook)
    }
    pub(super) fn add_tick(random: bool, hook: TickHook) -> u32 {
        add(if random { &RANDOM } else { &SCHEDULED }, hook)
    }

    #[doc(hidden)]
    pub fn __call_placed(n: u32, ctx: &host::PlacedContext) {
        let ran = PLACED.with_borrow(|v| v.get(n as usize).map(|h| h(&PlacedContext(ctx))));
        ran.unwrap_or_else(|| panic!("the server asked for on_placed hook {n}, which this mod never registered"));
    }

    #[doc(hidden)]
    pub fn __call_neighbor_changed(n: u32, ctx: &host::NeighborContext) {
        let ran = NEIGHBOR.with_borrow(|v| v.get(n as usize).map(|h| h(&NeighborContext(ctx))));
        ran.unwrap_or_else(|| panic!("the server asked for on_neighbor_changed hook {n}, which this mod never registered"));
    }

    /// Older servers' ways in, which this package never sees: it needs a server with `state-about`.
    #[doc(hidden)]
    pub fn __call_tick(hook: u32, random: bool, ctx: &host::TickContext) {
        run_tick(hook, random, &TickContext { ctx, at: pos(ctx.pos()), state: ctx.state().number() });
    }

    #[doc(hidden)]
    pub fn __call_random_ticks(ticks: Vec<(u32, host::TickContext)>) {
        ticks.into_iter().for_each(|(hook, ctx)| __call_tick(hook, true, &ctx));
    }

    #[doc(hidden)]
    pub fn __call_ticks(ticks: Vec<host::Tick>) {
        for host::Tick { hook, random, at, state, ctx } in ticks {
            run_tick(hook, random, &TickContext { ctx: &ctx, at: pos(at), state });
            // `ctx` drops here: the server gets it back.
        }
    }

    fn run_tick(n: u32, random: bool, ctx: &TickContext) {
        let list = if random { &RANDOM } else { &SCHEDULED };
        let ran = list.with_borrow(|v| v.get(n as usize).map(|h| h(ctx)));
        ran.unwrap_or_else(|| panic!("the server asked for tick hook {n} (random: {random}), which this mod never registered"));
    }

    pub(super) fn add_block_tick(hook: BlockTickHook) -> u32 {
        add(&BLOCK, hook)
    }

    #[doc(hidden)]
    pub fn __call_block_ticks(ticks: Vec<(u32, host::BlockContext)>) {
        __call_working_blocks(ticks.into_iter().map(|(hook, ctx)| host::BlockTick { hook, at: ctx.pos(), state: ctx.state().number(), ctx }).collect());
    }

    #[doc(hidden)]
    pub fn __call_working_blocks(ticks: Vec<host::BlockTick>) {
        BLOCK.with_borrow(|v| {
            for host::BlockTick { hook: n, at, state, ctx } in ticks {
                let hook = v.get(n as usize).unwrap_or_else(|| panic!("the server asked for block tick hook {n}, which this mod never registered"));
                hook(&BlockContext { kept: Kept(ctx.kept()), ctx: &ctx, at: pos(at), state });
            }
        });
    }

    pub(super) fn add_used(hook: UsedHook) -> u32 {
        USED.with_borrow_mut(|v| {
            v.push(hook);
            u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
        })
    }

    pub(super) fn add_placed_as(hook: PlacedAsHook) -> u32 {
        PLACED_AS.with_borrow_mut(|v| {
            v.push(hook);
            u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
        })
    }
    #[doc(hidden)]
    pub fn __call_placed_as(n: u32, ctx: &host::PlacingContext) -> Option<host::BlockState> {
        PLACED_AS
            .with_borrow(|v| v.get(n as usize).map(|h| h(&PlacingContext(ctx))))
            .unwrap_or_else(|| panic!("the server asked for placed_as hook {n}, which this mod never registered"))
            .map(State::into_handle)
    }
    pub(super) fn add_drops(hook: DropsHook) -> u32 {
        DROPS.with_borrow_mut(|v| {
            v.push(hook);
            u32::try_from(v.len() - 1).expect("fewer than 4 billion hooks")
        })
    }

    #[doc(hidden)]
    pub fn __call_used(n: u32, ctx: &host::UseContext) -> super::bindings::Used {
        let used = USED.with_borrow(|v| v.get(n as usize).map(|h| h(&UseContext(ctx))));
        match used.unwrap_or_else(|| panic!("the server asked for on_used hook {n}, which this mod never registered")) {
            Used::Handled => super::bindings::Used::Handled,
            Used::Pass => super::bindings::Used::Pass,
        }
    }

    #[doc(hidden)]
    pub fn __call_drops(n: u32, ctx: &host::DropsContext) -> super::bindings::Drops {
        let drops = DROPS.with_borrow(|v| v.get(n as usize).map(|h| h(&DropsContext(ctx))));
        match drops.unwrap_or_else(|| panic!("the server asked for on_drops hook {n}, which this mod never registered")) {
            Drops::Default => super::bindings::Drops::Default,
            Drops::Items(list) => super::bindings::Drops::Items(list),
        }
    }
}

/// What a mod's `register` gets.
pub struct Registrar {
    _private: (),
}

/// Declares a saved data key with the server; the key, kept for the mod's calls.
fn declare(scope: host::DataScope, key: &str) -> &'static str {
    host::declare_data(scope, key);
    Box::leak(key.to_owned().into_boxed_str())
}

/// A block a mod registered. If its registration failed, the error is reported when registration
/// ends and anything done with it is skipped.
#[derive(Debug, Clone, Copy)]
pub struct ModBlock(u32);

/// An item a mod registered.
#[derive(Debug, Clone, Copy)]
pub struct ModItem(u32);

/// What `Registrar::migrate_rename` takes: a handle from registering a block, an item, a mob, an attribute, an effect, a potion or a sound.
pub trait Renamed {
    #[doc(hidden)]
    fn rename(self, old_name: &str);
}

impl Renamed for ModBlock {
    fn rename(self, old_name: &str) {
        host::migrate_rename(old_name, self.0);
    }
}

impl Renamed for ModItem {
    fn rename(self, old_name: &str) {
        host::migrate_item(old_name, self.0);
    }
}

/// Its spawn egg's old name goes along.
impl Renamed for mobs::ModMob {
    fn rename(self, old_name: &str) {
        host::migrate_entry("mob", old_name, self.name());
    }
}

impl Renamed for biomes::ModBiome {
    fn rename(self, old_name: &str) {
        host::migrate_entry("biome", old_name, self.name());
    }
}

/// Its land goes along, and players, beds and compasses in it.
impl Renamed for dimensions::ModDimension {
    fn rename(self, old_name: &str) {
        host::migrate_entry("dimension", old_name, self.name());
    }
}

impl Renamed for attributes::ModAttribute {
    fn rename(self, old_name: &str) {
        host::migrate_entry("attribute", old_name, self.name());
    }
}

impl Renamed for effects::ModEffect {
    fn rename(self, old_name: &str) {
        host::migrate_entry("effect", old_name, self.name());
    }
}

impl Renamed for effects::ModPotion {
    fn rename(self, old_name: &str) {
        host::migrate_entry("potion", old_name, self.name());
    }
}

impl Renamed for sounds::Sound {
    fn rename(self, old_name: &str) {
        host::migrate_entry("sound", old_name, self.name());
    }
}

impl Registrar {
    #[doc(hidden)]
    pub fn __new() -> Self {
        Self { _private: () }
    }

    /// This mod's id.
    #[must_use]
    pub fn owner(&self) -> &'static str {
        static OWNER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        OWNER.get_or_init(host::owner)
    }

    /// Runs before a player breaks a block: `Verdict::Cancel` stops it (see `events`).
    pub fn on_block_break(&mut self, handler: impl Fn(&events::BreakEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        host::on_block_break(events::add_break(Box::new(handler)));
    }
    /// Runs after a player broke a block (its loot comes right after).
    pub fn on_block_broken(&mut self, handler: impl Fn(&events::BrokenEvent<'_>) + Send + Sync + 'static) {
        host::on_block_broken(events::add_broken(Box::new(handler)));
    }
    /// Runs after a player placed a block.
    pub fn on_block_placed(&mut self, handler: impl Fn(&events::PlacedEvent<'_>) + Send + Sync + 'static) {
        host::on_block_placed(events::add_placed(Box::new(handler)));
    }
    /// Runs once a player is fully in the world (items given stay).
    pub fn on_player_joined(&mut self, handler: impl Fn(&events::JoinedEvent<'_>) + Send + Sync + 'static) {
        host::on_player_joined(events::add_joined(Box::new(handler)));
    }
    /// Runs as a player leaves (only world changes count).
    pub fn on_player_left(&mut self, handler: impl Fn(&events::LeftEvent<'_>) + Send + Sync + 'static) {
        host::on_player_left(events::add_left(Box::new(handler)));
    }

    /// Runs on every loot roll (block drops, chests, mobs, fishing...), and may change its items. It can't
    /// change the world, and should be short.
    pub fn on_loot(&mut self, handler: impl Fn(&events::LootEvent<'_>) + Send + Sync + 'static) {
        host::on_loot(events::add_loot(Box::new(handler)));
    }

    /// Before a living entity is hurt (players too): `Verdict::Cancel` stops the hit, `ev.set_amount` changes
    /// it. Not asked for `/kill` and the void.
    pub fn on_entity_damage(&mut self, handler: impl Fn(&events_ii::DamageEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        host::on_entity_damage(events_ii::add_damage(Box::new(handler)));
    }
    /// After a hit landed on a living entity (the health is taken).
    pub fn on_entity_damaged(&mut self, handler: impl Fn(&events_ii::DamagedEvent<'_>) + Send + Sync + 'static) {
        host::on_entity_damaged(events_ii::add_damaged(Box::new(handler)));
    }
    /// After a living entity died (players too; not a totem save).
    pub fn on_entity_death(&mut self, handler: impl Fn(&events_ii::DeathEvent<'_>) + Send + Sync + 'static) {
        host::on_entity_death(events_ii::add_death(Box::new(handler)));
    }
    /// At the end of every server tick, with every world idle.
    pub fn on_server_tick(&mut self, handler: impl Fn(&events_ii::ServerEvent<'_>) + Send + Sync + 'static) {
        host::on_server_tick(events_ii::add_server(0, Box::new(handler)));
    }
    /// Once, at the end of the first tick, before any player has joined.
    pub fn on_server_started(&mut self, handler: impl Fn(&events_ii::ServerEvent<'_>) + Send + Sync + 'static) {
        host::on_server_started(events_ii::add_server(1, Box::new(handler)));
    }
    /// Once at shutdown, after players were disconnected and before their data and the worlds are saved.
    pub fn on_server_stopping(&mut self, handler: impl Fn(&events_ii::ServerEvent<'_>) + Send + Sync + 'static) {
        host::on_server_stopping(events_ii::add_server(2, Box::new(handler)));
    }
    /// A player right-clicks with an item, not at a block: `UseVerdict::Cancel` stops it, `Handled` says the mod
    /// did it. Also asked when using a block with an item that works on air too (an ender pearl).
    pub fn on_item_use(&mut self, handler: impl Fn(&events_ii::ItemUseEvent<'_>) -> events_ii::UseVerdict + Send + Sync + 'static) {
        host::on_item_use(events_ii::add_use(Box::new(handler)));
    }
    /// A player right-clicks a block, before the block's own use and placing (a cancel stops both).
    pub fn on_block_use(&mut self, handler: impl Fn(&events_ii::BlockUseEvent<'_>) -> events_ii::UseVerdict + Send + Sync + 'static) {
        host::on_block_use(events_ii::add_use(Box::new(handler)));
    }
    /// A player right-clicks an entity.
    pub fn on_entity_use(&mut self, handler: impl Fn(&events_ii::EntityUseEvent<'_>) -> events_ii::UseVerdict + Send + Sync + 'static) {
        host::on_entity_use(events_ii::add_use(Box::new(handler)));
    }
    /// A player's chat line, before it is sent: `Verdict::Cancel` drops it. Commands aren't asked.
    pub fn on_chat(&mut self, handler: impl Fn(&events_ii::ChatEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        host::on_chat(events_ii::add_chat(Box::new(handler)));
    }
    /// Every living player, every tick: keep it short.
    pub fn on_player_tick(&mut self, handler: impl Fn(&events_ii::PlayerTickEvent<'_>) + Send + Sync + 'static) {
        host::on_player_tick(events_ii::add_player(false, Box::new(handler)));
    }
    /// A kind of recipes of the mod's own: `let polishing = reg.recipe_kind("polishing").inputs(1..=2).number("time", 100).register();`. Its
    /// recipes are files beside vanilla's, `data/<mod>/recipe/*.json` with `"type": "<mod>:polishing"`, also from other mods. A machine asks
    /// `ctx.recipe(polishing, &["input"])` and makes it with `ctx.craft(&recipe, "output")`.
    pub fn recipe_kind(&mut self, name: &str) -> recipe_kinds::RecipeKindBuilder {
        recipe_kinds::RecipeKindBuilder::new(name)
    }
    /// An extra slot players wear things in: `reg.extra_slot("ring").count(2).register()`. Eight names mean the same to every mod: `head`,
    /// `necklace`, `back`, `belt`, `hands`, `ring`, `feet` and `charm`; an item that goes in one (`ItemBuilder::extra_slot`) adds it by itself, so
    /// this is for more than one of them, or for a slot of the mod's own (`"socket"`, `example_gems:socket` for others).
    pub fn extra_slot(&mut self, name: &str) -> worn::SlotBuilder {
        worn::SlotBuilder::new(name)
    }
    /// Something was put on or taken off an extra slot, any mod's: `ctx.is_on()` says which. Not at a join or a respawn.
    pub fn on_worn_changed(&mut self, handler: impl Fn(&worn::WornContext<'_>) + Send + Sync + 'static) {
        host::on_worn_changed(worn::store(handler));
    }
    /// A player is back in the world after dying (`ev.after_death()`) or leaving the End.
    pub fn on_player_respawned(&mut self, handler: impl Fn(&events_ii::RespawnEvent<'_>) + Send + Sync + 'static) {
        host::on_player_respawned(events_ii::add_player(true, Box::new(handler)));
    }
    /// A player is in another dimension than a tick ago: `ev.from()`, `ev.to()`. Not for a respawn (`on_player_respawned`).
    pub fn on_dimension_changed(&mut self, handler: impl Fn(&events_ii::DimensionEvent<'_>) + Send + Sync + 'static) {
        host::on_dimension_changed(events_ii::add_dimension(Box::new(handler)));
    }
    /// A player has completed an advancement, any mod's or vanilla's, by playing or by a command: `ev.name()`. It runs at
    /// their next tick, after its rewards.
    pub fn on_advancement(&mut self, handler: impl Fn(&events_ii::AdvancementEvent<'_>) + Send + Sync + 'static) {
        host::on_advancement(events_ii::add_advancement(Box::new(handler)));
    }

    /// Declares a permission of the mod's own, `<mod id>.<name>` (api.md 9d): no for players until a group or rule
    /// allows it (ops have it), or yes until one denies it with `.everyone()`. Ask it in hooks:
    /// `ev.allowed(&permission)`. `name`: lowercase letters, digits, `_` and `-`, dots between parts.
    pub fn permission(&mut self, name: &str) -> permissions::Permission {
        host::declare_permission(name);
        permissions::Permission::new(Box::leak(name.to_owned().into_boxed_str()))
    }

    /// A setting admins can change, in `config/weld/<mod id>.toml` (made on the first start):
    /// `let radius = reg.setting("sense_radius", 8).range(1, 16).help("How far it reaches.").register();`, then
    /// `radius.get()` in any hook. Its type is the default's: a number, `bool`, `String`, a list, a map, or a struct
    /// with serde's derives. `name`: lowercase letters, digits and `_`, with dots for tables.
    pub fn setting<T: setting::SettingValue>(&mut self, name: &str, default: T) -> settings::SettingBuilder<T> {
        settings::SettingBuilder::new(name, default)
    }

    /// A value kept per player across restarts (api.md 9c), as JSON: `get`, `set`, `update`, `remove` by the
    /// player's id (`ev.player_id()`). Per domain, like SteelMC's player files. `key`: lowercase letters, digits
    /// and `_-./`, once per mod.
    pub fn player_data<T>(&mut self, key: &str) -> saved::PlayerData<T> {
        saved::PlayerData::new(declare(host::DataScope::Player, key))
    }
    /// A value kept per world (dimension) across restarts, reached through a hook's world (`ev.world()`).
    pub fn world_data<T>(&mut self, key: &str) -> saved::WorldData<T> {
        saved::WorldData::new(declare(host::DataScope::World, key))
    }
    /// A value kept for the whole server (every world of a domain), reached through a hook's world.
    pub fn server_data<T>(&mut self, key: &str) -> saved::ServerData<T> {
        saved::ServerData::new(declare(host::DataScope::Server, key))
    }
    /// A value kept per chunk, by a hook's world and any position in the chunk. Only loaded chunks have values.
    pub fn chunk_data<T>(&mut self, key: &str) -> saved::ChunkData<T> {
        host::declare_place_data(host::PlaceScope::Chunk, key);
        saved::ChunkData::new(Box::leak(key.to_owned().into_boxed_str()))
    }
    /// A value kept per block, by a hook's world and the block's position. It belongs to the block there when
    /// it's set, and goes when that block is broken or replaced by another (pistons don't carry it).
    pub fn block_data<T>(&mut self, key: &str) -> saved::BlockData<T> {
        host::declare_place_data(host::PlaceScope::Block, key);
        saved::BlockData::new(Box::leak(key.to_owned().into_boxed_str()))
    }
    /// A value kept with a creature or any other entity that's saved, a mod's or vanilla's: `get(&ev.entity())`, `set`, `update`, `remove`. It goes
    /// when the entity does. A player's stays, as `player_data` (per domain), so a key can't be both.
    pub fn entity_data<T>(&mut self, key: &str) -> saved::EntityData<T> {
        host::declare_entity_data(key);
        saved::EntityData::new(Box::leak(key.to_owned().into_boxed_str()))
    }

    /// A value kept on an item, wherever it goes: `get(&ev.held())`, `set`, `update`, `remove`. At most 2 KB; players' games get it with the
    /// item, so it's no place for secrets.
    pub fn item_data<T>(&mut self, key: &str) -> saved::ItemData<T> {
        host::declare_item_data(key);
        saved::ItemData::new(Box::leak(key.to_owned().into_boxed_str()))
    }

    /// Goes through blocks (vanilla and every mod's) at the end of registration: `.with_tag(..).each(..)`.
    pub fn blocks(&mut self) -> Blocks<'_> {
        Blocks { _reg: self, tag: None }
    }

    /// Changes the drops of a block this mod doesn't own (vanilla's or another mod's); `Loot::current()` is
    /// its drops as they stand. Applied once every mod has registered, in load order.
    pub fn change_drops(&mut self, block: impl BlockName, loot: loot::Loot) {
        let (nodes, current) = changed_loot(&loot);
        host::change_drops(&block.block_key(), &nodes, &current);
    }

    /// Keeps this screen's slots and bars in a vanilla block, every one of them: using it opens the screen, its items are saved, drop when
    /// it's broken, and hoppers and comparators work with it. `reg.keep_in("minecraft:bookshelf", shelf)`. Not a block that keeps something
    /// itself, as a chest, nor one in two parts, as a door; and take one players put down, not one the land is made of.
    pub fn keep_in(&mut self, block: &str, menu: menus::ModMenu) {
        host::keep_in(block, menu.0);
    }

    /// Changes any other loot table, vanilla's or a mod's: chests, mobs, fishing and so on. `Loot::current()` is what it
    /// gives as it stands: `reg.change_loot("minecraft:chests/simple_dungeon", Loot::current().chance(0.3, |l|
    /// l.item("ruby:ruby")))`. For a mob, an enchantment's level is the one on its attacker's weapon.
    pub fn change_loot(&mut self, table: &str, loot: loot::Loot) {
        let (nodes, current) = changed_loot(&loot);
        host::change_loot(table, &nodes, &current);
    }

    /// Starts a new block, `<mod id>:<name>`. Needs `copy_of`; finish with `register()`.
    pub fn block(&mut self, name: &str) -> BlockBuilder {
        BlockBuilder { inner: host::BlockBuilder::new(name), own: block_states::OwnStates::default() }
    }

    /// A block with its stairs, slab, wall and what else is asked for: `reg.block_set("ruby_bricks").copy_of("minecraft:stone_bricks")
    /// .stairs().slab().wall().register()`. Each has its item, drops, recipes and looks; the mod ships one picture,
    /// `textures/block/ruby_bricks.png` (a door and a trapdoor have their own, as in vanilla). A file of the mod's own wins.
    pub fn block_set(&mut self, name: &str) -> block_set::SetBuilder {
        block_set::SetBuilder::new(name)
    }

    /// A whole kind of wood: log, wood, both stripped by an axe, planks, stairs, slab, fence, gate, door, trapdoor, button, pressure
    /// plate, leaves, and a sapling that grows. `reg.wood("gemwood").planks_like("minecraft:cherry_planks").register()`. The mod ships
    /// the pictures vanilla has for a wood, by the same names.
    pub fn wood(&mut self, name: &str) -> block_set::WoodBuilder {
        block_set::WoodBuilder::new(name)
    }

    /// Starts a new item, `<mod id>:<name>`. Needs `copy_of`; finish with `register()`.
    pub fn item(&mut self, name: &str) -> ItemBuilder {
        ItemBuilder { inner: host::ItemBuilder::new(name), gear: gear::GearSpec::default() }
    }

    /// Tools, armour or both of one material, `<name>_pickaxe` to `<name>_boots`, each as vanilla's of that tier, crafted from and repaired with
    /// the material (an item, or `"#a_mod:a_tag"`). `tune` has the last word on each:
    /// `reg.gear_set("ruby", Tier::Diamond, "example_gems:ruby", &Gear::ALL, |gear, item| if gear == Gear::Sword { item.attack(8.0, 1.6) } else { item })`.
    /// The mod ships a picture for each, `textures/item/ruby_pickaxe.png`, and for armour `textures/entity/equipment/humanoid/ruby.png` and
    /// `humanoid_leggings/ruby.png`.
    pub fn gear_set(&mut self, name: &str, tier: loot::Tier, material: &str, pieces: &[gear::Gear], tune: impl Fn(gear::Gear, ItemBuilder) -> ItemBuilder) -> gear::GearSet<ModItem> {
        let mut items = Vec::new();
        for &gear in pieces {
            let mut item = self.item(&format!("{name}_{}", gear.name())).gear(gear, tier).made_of(material);
            if gear.is_armor() {
                item = item.worn_texture(name);
            }
            items.push((gear, tune(gear, item).register()));
        }
        gear::GearSet { items }
    }

    /// Starts a mod screen, `<mod id>:<name>`.
    pub fn menu(&mut self, name: &str) -> menus::MenuBuilder {
        menus::MenuBuilder { inner: host::MenuBuilder::new(name) }
    }

    /// Starts a sound, `<mod id>:<name>`, for the mod's `assets/<mod id>/sounds/<name>.ogg` (step9g.md); with `<name>_1.ogg`,
    /// `<name>_2.ogg`, .. one is picked each time. Finish with `register()`, and play it with `ctx.world().sound(pos, it)`.
    pub fn sound(&mut self, name: &str) -> sounds::SoundBuilder {
        sounds::SoundBuilder { name: name.to_owned(), subtitle: None, range: None }
    }

    /// Starts an attribute, `<mod id>:<name>`, a number living entities have that mods and items can change (step9g.md):
    /// `reg.attribute("gem_luck").range(0.0, 10.0).on_players().register()`. Read it with `ctx.player().attribute(it)`.
    pub fn attribute(&mut self, name: &str) -> attributes::AttributeBuilder {
        attributes::AttributeBuilder { name: name.to_owned(), spec: attributes::AttributeSpec::default() }
    }

    /// Changes one of vanilla's attributes: its range (`"minecraft:max_health"` stops at 1024 without this), or what a kind
    /// of entity starts with: `reg.change_attribute("minecraft:max_health").on("minecraft:zombie", 40.0).register()`.
    pub fn change_attribute(&mut self, name: &str) -> attributes::AttributeChange {
        attributes::AttributeChange { name: name.to_owned(), spec: attributes::AttributeSpec::default() }
    }

    /// Starts an ore the world generates (step9h.md):
    /// `reg.ore("ruby_ore").replaces("#minecraft:stone_ore_replaceables", "ruby_ore").vein(5).per_chunk(6).between(-48, 32).register()`.
    /// It's in chunks made from then on, not in those a world already has. A file of the mod's with its name,
    /// `data/<mod id>/worldgen/placed_feature/ruby_ore.json` (or `feature/`), wins over the call.
    pub fn ore(&mut self, name: &str) -> features::OreBuilder {
        features::OreBuilder::new(name)
    }

    /// Lets biomes generate a placed feature, a file's (`data/<mod id>/worldgen/placed_feature/<name>.json`) or vanilla's:
    /// `reg.generate("ruby_geode", Step::LocalModifications, "#minecraft:is_overworld")`. The biomes are one's name or a
    /// `#tag`; call it again for more. Vanilla's own stay where they were for the same seed.
    pub fn generate(&mut self, feature: &str, step: features::Step, biomes: &str) {
        host::generate(feature, Some(features::step(step)), biomes);
    }

    /// Stops biomes from generating a placed feature: `reg.dont_generate("minecraft:ore_diamond", "#minecraft:is_overworld")`.
    /// The other features stay where they were for the same seed.
    pub fn dont_generate(&mut self, feature: &str, biomes: &str) {
        host::generate(feature, None, biomes);
    }

    /// Starts a biome (step9j.md): like a vanilla one, and what differs.
    /// `reg.biome("ruby_grove").copy_of("minecraft:birch_forest").instead_of("#minecraft:is_forest", 0.1).grass(0xb04060).register()`.
    /// It's in land made from then on. `data/<mod id>/worldgen/biome/<name>.json`, in vanilla's format, says more, field by field.
    /// Its ground is the copied biome's until `.ground(..)`, `.replaces(..)` or `.surface_of(..)` say otherwise.
    pub fn biome(&mut self, name: &str) -> biomes::BiomeBuilder {
        biomes::BiomeBuilder::new(name)
    }

    /// Starts a dimension (step9j.md): one of the lands the server can make, with its own hills, biomes, blocks and sky.
    /// `reg.dimension("ruby_depths").land(Land::Overworld).biome("ruby_grove", 3).biome("minecraft:dark_forest", 1).night().register()`.
    /// Its world is made at the next start, in the default domain, unless `worlds.toml` lists it (`generator = "<mod id>:<name>"`). Get
    /// there with `/weld go <mod id>:<name>` or `entity.send(..)`.
    pub fn dimension(&mut self, name: &str) -> dimensions::DimensionBuilder {
        dimensions::DimensionBuilder::new(name)
    }

    /// Starts a building the world generates (step9h.md), from a structure file, what a structure block saves:
    /// `reg.building("ruby_shrine").in_biomes("#minecraft:is_forest").every(24).register()` for
    /// `data/<mod id>/structure/ruby_shrine.nbt`. It's in chunks made from then on. A chest in it with a loot table is filled at
    /// first opening. For more than one part, give it jigsaw blocks and write their pools (`worldgen/template_pool/`).
    pub fn building(&mut self, name: &str) -> features::BuildingBuilder {
        features::BuildingBuilder::new(name)
    }

    /// Adds a building to one of the pools vanilla (or a mod) builds from: a new house in villages is
    /// `reg.add_to_pool("minecraft:village/plains/houses", "gem_stall", 3)`, with the weight against the others there (most have 1
    /// to 5). It needs a jigsaw block at its door. Mods' additions add up; a seed's villages change with them.
    pub fn add_to_pool(&mut self, pool: &str, building: &str, weight: u32) {
        host::add_to_pool(pool, building, weight);
    }

    /// Lets a structure stand where one of a set would: `reg.add_to_set("minecraft:villages", "desert_town", 1)`.
    pub fn add_to_set(&mut self, set: &str, structure: &str, weight: u32) {
        host::add_to_set(set, structure, weight);
    }

    /// Stops a structure from being built, in new chunks: `reg.dont_generate_structure("minecraft:mansion")`.
    pub fn dont_generate_structure(&mut self, structure: &str) {
        host::dont_generate_structure(structure);
    }

    /// What an enchantment does in code, for a player who wears or holds it:
    /// `reg.enchantment_code("example_gems:gem_finder").on_block_broken(|ev, level| ..)`. The enchantment itself is a file,
    /// `data/<mod id>/enchantment/<name>.json` (step9g.md); vanilla's names work too.
    pub fn enchantment_code(&mut self, name: &str) -> enchantments::EnchantmentCode<'_> {
        enchantments::EnchantmentCode::new(self, name)
    }

    /// Starts an effect, `<mod id>:<name>`, as speed or poison is (step9g.md):
    /// `reg.effect("ruby_sight").beneficial().every(20, |ctx| ..).register()`, with its picture (18 by 18) in the mod's
    /// `assets/<mod id>/textures/mob_effect/<name>.png`. Give it with `ctx.player().give_effect(it, ticks, level)`.
    pub fn effect(&mut self, name: &str) -> effects::EffectBuilder {
        effects::EffectBuilder::new(name)
    }

    /// Starts a mob, `<mod id>:<name>` (step9i.md):
    /// `reg.mob("ruby_golem").size(1.4, 2.7).health(60.0).attack(8.0).goals(|g| g.float().melee(1.0).stroll(0.6)).register()`.
    /// `/summon` makes one.
    pub fn mob(&mut self, name: &str) -> mobs::MobBuilder {
        mobs::MobBuilder::new(name)
    }

    /// Adds an animal, `<mod id>:<name>`: a mob that has young and is bred with its food:
    /// `reg.animal("ruby_beetle").food("#example_gems:beetle_food").goals(|g| g.like_a_cow()).register()`.
    pub fn animal(&mut self, name: &str) -> mobs::MobBuilder {
        mobs::MobBuilder::new(name).kind(mobs::MobKind::Animal)
    }

    /// Starts a potion, `<mod id>:<name>`: `reg.potion("ruby_sight").effect(sight, 3600, 1).register()`. The bottle, the
    /// splash and the lingering one and the arrow come by themselves; `ctx.give(&it.bottle(), 1)` gives one.
    pub fn potion(&mut self, name: &str) -> effects::PotionBuilder {
        effects::PotionBuilder::new(name)
    }

    /// Starts a particle, `<mod id>:<name>`, for the mod's `assets/<mod id>/textures/particle/<name>.png` (step9g.md); with
    /// `<name>_0.png`, `<name>_1.png`, .. they're shown one after another. Finish with `register()`, and show it with
    /// `ctx.world().particles(pos, it)`.
    pub fn particle(&mut self, name: &str) -> particles::ParticleBuilder {
        particles::ParticleBuilder { name: name.to_owned(), look: particles::Look::default() }
    }

    /// Starts a HUD element, `<mod id>:<name>`: a bar, a line of text or an icon, placed on the screen.
    pub fn hud(&mut self, name: &str) -> hud::HudBuilder {
        hud::HudBuilder { inner: host::HudBuilder::new(name) }
    }

    /// Starts a command, `/<name>` (api.md 9d): its permission is `<mod id>.command.<name>` (ops only unless
    /// `.everyone()`); if vanilla or an earlier mod has the name, it's also `/<mod id>:<name>`.
    pub fn command(&mut self, name: &str) -> commands::CommandBuilder {
        commands::CommandBuilder::new(name)
    }

    /// Starts a key binding, `<mod id>:<name>`, with hooks for when a player presses and releases it.
    pub fn key(&mut self, name: &str) -> keys::KeyBuilder {
        keys::KeyBuilder { inner: host::KeyBuilder::new(name) }
    }

    /// Runs `hook` for each message the mod's client part (`[client]` in `mod.toml`) sends on `channel`, in
    /// the sending player's tick. Answer with `ctx.send_to_client(..)`.
    pub fn on_client_message(&mut self, channel: &str, hook: impl Fn(&messages::MessageContext<'_>, &[u8]) + Send + Sync + 'static) {
        host::on_client_message(channel, messages::store(hook));
    }

    /// Before a player's block is placed: `Verdict::Cancel` leaves it in their hand (`happenings`).
    pub fn on_block_place(&mut self, handler: impl Fn(&happenings::PlaceEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        happenings::add(host_hooks::Happens::Place, false, move |h| handler(&happenings::PlaceEvent(h)));
    }
    /// Before an explosion does anything: `ev.spare(blocks)` and `ev.spare_entity(..)` keep some whole, `Verdict::Cancel` stops all of it.
    pub fn on_explosion(&mut self, handler: impl Fn(&happenings::ExplosionEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        happenings::add(host_hooks::Happens::Explosion, false, move |h| handler(&happenings::ExplosionEvent(h)));
    }
    /// Before a creature is new in the world; `ev.reason()` says how it comes. Not asked for ones that come with a chunk.
    pub fn on_entity_spawn(&mut self, handler: impl Fn(&happenings::SpawnEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        happenings::add(host_hooks::Happens::Spawn, false, move |h| handler(&happenings::SpawnEvent(h)));
    }
    /// Before a mob goes because nobody is near: `Verdict::Cancel` keeps it.
    pub fn on_entity_despawn(&mut self, handler: impl Fn(&happenings::DespawnEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        happenings::add(host_hooks::Happens::Despawn, false, move |h| handler(&happenings::DespawnEvent(h)));
    }
    /// Before a player, or a mob, picks up an item, an arrow or experience. Asked again and again while they stand there.
    pub fn on_pickup(&mut self, handler: impl Fn(&happenings::PickupEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        happenings::add(host_hooks::Happens::Pickup, false, move |h| handler(&happenings::PickupEvent(h)));
    }
    /// Before something thrown or shot hits: `Verdict::Cancel` lets it fly on through an entity; at a block it's gone, and an arrow only sticks.
    pub fn on_projectile_hit(&mut self, handler: impl Fn(&happenings::ProjectileHitEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        happenings::add(host_hooks::Happens::Hit, false, move |h| handler(&happenings::ProjectileHitEvent(h)));
    }
    /// Before a player lies down, once a bed (or a mod's own) would let them.
    pub fn on_sleep(&mut self, handler: impl Fn(&happenings::SleepEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        happenings::add(host_hooks::Happens::Sleep, false, move |h| handler(&happenings::SleepEvent(h)));
    }
    /// After a player threw an item, when the tick ends.
    pub fn on_item_dropped(&mut self, handler: impl Fn(&happenings::DroppedEvent<'_>) + Send + Sync + 'static) {
        happenings::add(host_hooks::Happens::Dropped, false, move |h| {
            handler(&happenings::DroppedEvent(h));
            events::Verdict::Allow
        });
    }

    /// Told when a player has eaten or drunk something up (`ev.player()`, `ev.item()`): `if ev.item().is("example_gems:ruby_pie") { .. }`.
    pub fn on_eaten(&mut self, handler: impl Fn(&happenings::EatenEvent<'_>) + Send + Sync + 'static) {
        happenings::add(host_hooks::Happens::Eaten, false, move |h| {
            handler(&happenings::EatenEvent(h));
            events::Verdict::Allow
        });
    }
    /// After a player took what a grid, a furnace or the like made, when the tick ends.
    pub fn on_crafted(&mut self, handler: impl Fn(&happenings::CraftedEvent<'_>) + Send + Sync + 'static) {
        happenings::add(host_hooks::Happens::Crafted, false, move |h| {
            handler(&happenings::CraftedEvent(h));
            events::Verdict::Allow
        });
    }
    /// After a player got up, when the tick ends; `ev.slept_well()`: for the whole night.
    pub fn on_woke(&mut self, handler: impl Fn(&happenings::WokeEvent<'_>) + Send + Sync + 'static) {
        happenings::add(host_hooks::Happens::Woke, false, move |h| {
            handler(&happenings::WokeEvent(h));
            events::Verdict::Allow
        });
    }
    /// Before a piston pushes or pulls. A refused pull leaves the blocks, and the arm comes back.
    pub fn on_piston(&mut self, handler: impl Fn(&happenings::PistonEvent<'_>) -> events::Verdict + Send + Sync + 'static) -> happenings::Across {
        happenings::Across::new(host_hooks::Happens::Piston, move |h| handler(&happenings::PistonEvent(h)))
    }
    /// Before water or lava flows into a block. Asked very often: `.across_chunks_only()` where that's enough.
    pub fn on_fluid_flow(&mut self, handler: impl Fn(&happenings::FlowEvent<'_>) -> events::Verdict + Send + Sync + 'static) -> happenings::Across {
        happenings::Across::new(host_hooks::Happens::Flow, move |h| handler(&happenings::FlowEvent(h)))
    }
    /// Runs `hook` with what the mod's searches find, a moment after `ctx.world().find_biome(&search, "minecraft:desert", pos, &player)` or
    /// `find_structure`. One can serve many searches: `ev.what()` says which.
    pub fn on_found(&mut self, hook: impl Fn(&asking::FoundEvent<'_>) + Send + Sync + 'static) -> asking::ModSearch {
        let search = asking::store(hook);
        host::on_found(search.0);
        search
    }

    /// A place on each player for a block or a creature they carry: `ctx.world().pick_up_block(pos, &held, &player)`, `entity.pick_up(&held,
    /// &player)`, `ctx.world().put_down(&held, &player, pos)`. It's kept with the player, with all that's in it, and put down where they die.
    /// `name`: as `player_data`'s.
    pub fn carried(&mut self, name: &str) -> asking::ModCarried {
        host::declare_carried(name);
        asking::ModCarried(name.to_owned())
    }

    /// Adds the item form of a block (what's held and placed).
    pub fn block_item(&mut self, block: ModBlock) -> ModItem {
        ModItem(host::block_item(block.0))
    }

    /// Adds a block to a block tag that already exists (e.g. "minecraft:mineable/pickaxe").
    pub fn block_tag(&mut self, tag: &str, block: ModBlock) {
        host::block_tag(tag, block.0);
    }

    /// Adds an item to an item tag that already exists.
    pub fn item_tag(&mut self, tag: &str, item: ModItem) {
        host::item_tag(tag, item.0);
    }

    /// Old saves have this block without `property` (the mod added it): they load with `default`.
    pub fn migrate_property(&mut self, block: ModBlock, property: &str, default: &str) {
        host::migrate_property(block.0, property, default);
    }

    /// A word of a block's own state has another name now: `reg.migrate_state(chair, "cushion", "red", "crimson")`. Without it, a
    /// word or a state that's gone loads as the usual one.
    pub fn migrate_state(&mut self, block: ModBlock, state: &str, old: &str, new: &str) {
        host::migrate_state(block.0, state, old, new);
    }

    /// Old saves call this `<mod id>:<old_name>`: they load it as `now`, a block (with its item), an item, a mob
    /// (with its spawn egg), an attribute, an effect, a potion or a sound.
    pub fn migrate_rename(&mut self, old_name: &str, now: impl Renamed) {
        now.rename(old_name);
    }

    /// This mod's creative tab. Every mod with items gets one, named after the mod, with its first item on
    /// it; this changes those: `reg.creative_tab().icon("ruby").name("Gems");`. Weld Client shows the tab.
    pub fn creative_tab(&mut self) -> &mut CreativeTab {
        // A zero-sized handle: leaking it allocates nothing.
        Box::leak(Box::new(CreativeTab { _private: () }))
    }
}

/// A mod's settings for its creative tab (`Registrar::creative_tab`).
#[derive(Debug)]
pub struct CreativeTab {
    _private: (),
}

impl CreativeTab {
    /// The item drawn on the tab: one of this mod's (`"ruby"`) or any other (`"minecraft:emerald"`).
    /// Without it, the mod's first item.
    pub fn icon(&mut self, item: &str) -> &mut Self {
        host::creative_tab_icon(item);
        self
    }

    /// The tab's name. Without it, the mod's name (`name` in `mod.toml`).
    pub fn name(&mut self, display: &str) -> &mut Self {
        host::creative_tab_name(display);
        self
    }
}

/// A block being built; see `Registrar::block`.
#[must_use = "finish the block with .register()"]
pub struct BlockBuilder {
    inner: host::BlockBuilder,
    own: block_states::OwnStates,
}

impl BlockBuilder {
    block_states::own_states_methods!(block_states);

    /// Decides itself how it's placed: the hook gets the state it would have (`ctx.state()`, with its facing, axis and water), the
    /// side and the spot clicked, and answers the state to place, or `None` for not here. Joints and rows come after it. The players'
    /// games wait for the server's answer.
    pub fn placed_as(self, hook: impl Fn(&hooks::PlacingContext<'_>) -> Option<hooks::State> + Send + Sync + 'static) -> Self {
        self.inner.placed_as(hooks::add_placed_as(Box::new(hook)));
        self
    }

    /// The vanilla block to start from: its settings, shapes, properties and drops. Required.
    pub fn copy_of(self, key: &str) -> Self {
        self.inner.copy_of(key);
        self
    }
    /// The vanilla block clients without the mod are shown. Defaults to `copy_of`.
    pub fn looks_like(self, key: &str) -> Self {
        self.inner.looks_like(key);
        self
    }
    /// The name players see on its item. Defaults to the name in title case.
    pub fn name(self, display: &str) -> Self {
        self.inner.name(display);
        self
    }
    /// Hardness and blast resistance together, as vanilla's `strength(x)` does.
    pub fn strength(self, value: f32) -> Self {
        self.inner.strength(value);
        self
    }
    /// How long it takes to break.
    pub fn hardness(self, value: f32) -> Self {
        self.inner.hardness(value);
        self
    }
    /// How well it stands up to explosions.
    pub fn blast_resistance(self, value: f32) -> Self {
        self.inner.blast_resistance(value);
        self
    }
    /// How slippery it is (vanilla 0.6; ice 0.98).
    pub fn friction(self, value: f32) -> Self {
        self.inner.friction(value);
        self
    }
    /// The light it gives in every state (0 to 15), instead of `copy_of`'s. `light_when` rules win over it.
    pub fn light(self, level: u8) -> Self {
        self.inner.light(level);
        self
    }
    /// The light it gives (0 to 15) in the states where `property` is `value`, as `light_when("lit", "true",
    /// 15)`; the last rule that matches wins, and other states give `light`'s level (none without it).
    pub fn light_when(self, property: &str, value: &str, level: u8) -> Self {
        self.inner.light_when(property, value, level);
        self
    }
    /// The tool and tier it needs: slower to mine with anything less, and `correct_tool()` in its drops
    /// holds only with it (all the presets use it).
    pub fn mined_with(self, tool: loot::Tool, tier: loot::Tier) -> Self {
        self.inner.mined_with(wire_tool(tool), wire_tier(tier));
        self
    }
    /// Its sounds, by name or the mod's own: `.sounds(BlockSounds::new().step(chime))` changes one,
    /// `BlockSounds::of("minecraft:amethyst_block")` takes another block's.
    pub fn sounds(self, sounds: sounds::BlockSounds) -> Self {
        self.inner.sounds(&sounds::wire(sounds));
        self
    }
    /// An axe makes this block of it, as of vanilla's logs: `.strips_to("stripped_ruby_log")`, one of the mod's or `minecraft:..`.
    /// What the two have in common stays: a log lies as it lay.
    pub fn strips_to(self, block: &str) -> Self {
        self.inner.strips_to(block);
        self
    }
    /// Grows into a tree, as a sapling: now and then where it's light, and by bone meal. `feature` is a `minecraft:tree`
    /// (`data/<mod>/worldgen/feature/ruby_tree.json`); given more than once, it takes one of them.
    pub fn grows_tree(self, feature: &str) -> Self {
        self.inner.grows_tree(feature);
        self
    }
    /// Its base behaviour is the copied block's own (a lamp lights from redstone). Some blocks act only
    /// partly as vanilla then; the server's log names them.
    pub fn vanilla_behavior(self) -> Self {
        self.inner.vanilla_behavior();
        self
    }
    /// Keeps this screen's slots and bars in the block: the items stay in it when the screen closes, are saved, drop when
    /// it's broken, and everyone who looks sees the same. Using the block opens the screen, unless `on_used` answers
    /// `Handled`. One screen per block; several blocks may keep the same screen, each its own items.
    pub fn keeps(self, menu: menus::ModMenu) -> Self {
        self.inner.keeps(menu.0);
        self
    }
    /// A slot no screen shows (a pedestal's item, a buffer), for the mod's hooks (`ctx.kept()`). It takes anything until
    /// `accepts`, `accepts_tag` or `take_only` say otherwise.
    pub fn slot(self, name: &str) -> Self {
        self.inner.slot(name);
        self
    }
    /// The last `slot` takes only this item from players and other blocks.
    pub fn accepts(self, item: &str) -> Self {
        self.inner.accepts(item);
        self
    }
    /// The last `slot` takes only items in this item tag from players and other blocks.
    pub fn accepts_tag(self, tag: &str) -> Self {
        self.inner.accepts_tag(tag);
        self
    }
    /// The last `slot` takes only what a recipe of this kind uses from players and other blocks.
    pub fn accepts_recipe(self, kind: recipe_kinds::ModRecipeKind) -> Self {
        self.accepts_tag(&kind.tag())
    }
    /// The last `slot` takes nothing from players and other blocks (an output).
    pub fn take_only(self) -> Self {
        self.inner.take_only();
        self
    }
    /// `count` slots at once, "items.0" and on; the hooks' calls also take them all by their one name. `accepts` and
    /// the like after it are for all of them.
    pub fn slots(self, name: &str, count: u32) -> Self {
        self.inner.slots(name, count);
        self
    }
    /// Its item keeps what's in it, as a shulker box: broken, it drops as one item with its slots, numbers and signal,
    /// and placed again it has them back. Shulker boxes and other such blocks can't go in it, nor it in them.
    pub fn keeps_items_when_broken(self) -> Self {
        self.inner.keeps_items_when_broken();
        self
    }
    /// Its item opens the screen in the hand too, with a right-click in the air: a backpack that can be put down. Needs `keeps` and
    /// `keeps_items_when_broken`.
    pub fn opens_in_hand(self) -> Self {
        self.inner.opens_in_hand();
        self
    }
    /// Shows this slot's item on the block, resting on the point `x`, `y`, `z` (in blocks from its lower north-west corner:
    /// `0.5, 1.0, 0.5` is on top, in the middle), standing and half a block big; `size`, `flat` and `spins` after it change
    /// that. Players see that slot's item, whether or not they may open the block.
    pub fn shows(self, slot: &str, x: f32, y: f32, z: f32) -> Self {
        self.inner.shows(slot, x, y, z);
        self
    }
    /// How big the last `shows` is, in blocks (a block shown as an item is half that).
    pub fn size(self, blocks: f32) -> Self {
        self.inner.shown_size(blocks);
        self
    }
    /// The last `shows` lies down instead of standing.
    pub fn flat(self) -> Self {
        self.inner.shown_flat();
        self
    }
    /// The last `shows` turns round slowly, as an item on the ground.
    pub fn spins(self) -> Self {
        self.inner.shown_spins();
        self
    }
    /// A number the block keeps, 0 to `max`, for the mod's hooks (`ctx.kept()`).
    pub fn number(self, name: &str, max: i32) -> Self {
        self.inner.number(name, max);
        self
    }
    /// The block's own work: runs every tick while it's awake, whether or not anyone looks (`BlockContext`: its slots
    /// and numbers, the world). Call `ctx.sleep()` when there's nothing to do; it wakes when something changes.
    pub fn on_block_tick(self, hook: impl Fn(&hooks::BlockContext<'_>) + Send + Sync + 'static) -> Self {
        self.inner.on_block_tick(hooks::add_block_tick(Box::new(hook)));
        self
    }
    /// Runs when a player right-clicks it (once per hand): `Used::Handled` ends it there, `Used::Pass` lets
    /// the base behaviour (and the held item's use) run.
    pub fn on_used(self, hook: impl Fn(&hooks::UseContext<'_>) -> hooks::Used + Send + Sync + 'static) -> Self {
        self.inner.on_used(hooks::add_used(Box::new(hook)));
        self
    }
    /// Decides its drops in code, the rare case `.drops(Loot)` can't express: `Drops::Default` gives the
    /// declared drops, `Drops::items(..)` others.
    pub fn on_drops(self, hook: impl Fn(&hooks::DropsContext<'_>) -> hooks::Drops + Send + Sync + 'static) -> Self {
        self.inner.on_drops(hooks::add_drops(Box::new(hook)));
        self
    }
    /// Runs after the block's state changes: placed, or changed while staying this block. Runs after the
    /// base. A hook that changes its own block here runs again for that change.
    pub fn on_placed(self, hook: impl Fn(&hooks::PlacedContext<'_>) + Send + Sync + 'static) -> Self {
        self.inner.on_placed(hooks::add_placed(Box::new(hook)));
        self
    }
    /// Runs after a neighbouring block changes (after the base's own reaction).
    pub fn on_neighbor_changed(self, hook: impl Fn(&hooks::NeighborContext<'_>) + Send + Sync + 'static) -> Self {
        self.inner.on_neighbor_changed(hooks::add_neighbor_changed(Box::new(hook)));
        self
    }
    /// Runs when a tick it asked for (`World::schedule_tick`) is due, after the base's.
    pub fn on_scheduled_tick(self, hook: impl Fn(&hooks::TickContext<'_>) + Send + Sync + 'static) -> Self {
        self.inner.on_scheduled_tick(hooks::add_tick(false, Box::new(hook)));
        self
    }
    /// Runs on random ticks (about every 68 seconds per block at the default tick speed), after the base's.
    /// Gives every state of the block random ticks.
    pub fn on_random_tick(self, hook: impl Fn(&hooks::TickContext<'_>) + Send + Sync + 'static) -> Self {
        self.inner.on_random_tick(hooks::add_tick(true, Box::new(hook)));
        self
    }
    /// What it drops (see `loot`). `Loot::current()` is only for `change_drops`.
    ///
    /// # Panics
    /// With `Loot::current()` in it (registration then fails with that message, as a woven mod's does).
    pub fn drops(self, loot: loot::Loot) -> Self {
        assert!(!loot.uses_current(), "`Loot::current()` is for changing another block's drops (`change_drops`), not a block's own");
        let nodes: Vec<_> = loot.to_nodes().into_iter().map(wire_node).collect();
        self.inner.drops(&nodes);
        self
    }
    /// Adds the block. On a mistake the error is reported once registration ends.
    pub fn register(self) -> ModBlock {
        if self.own.any() {
            self.inner.own_states(&wire_own(self.own));
        }
        ModBlock(self.inner.register())
    }
}

fn wire_own(own: block_states::OwnStates) -> host::OwnStates {
    use block_states::{Faces, Values};
    host::OwnStates {
        states: own
            .states
            .into_iter()
            .map(|(name, values)| {
                let values = match values {
                    Values::Words(words) => host::StateValues::Words(words),
                    Values::Number(from, to) => host::StateValues::Number((from, to)),
                    Values::Flag => host::StateValues::Flag,
                };
                (name, values)
            })
            .collect(),
        faces: match own.faces {
            Faces::Nowhere => host::Faces::Nowhere,
            Faces::Player => host::Faces::Player,
            Faces::All => host::Faces::All,
            Faces::Axis => host::Faces::Axis,
        },
        waterlogged: own.waterlogged,
        two_high: own.two_high,
        no_collision: own.no_collision,
        see_through: own.see_through,
        in_a_row: own.in_a_row,
        connects: own.connects,
        stands: own.stands,
        walls: own.walls,
        grows: own.grows,
        shapes: own.shapes.into_iter().map(|r| host::ShapeRule { when: r.when, also: r.also, boxes: r.boxes.into_iter().map(|[a, b, c, d, e, f]| (a, b, c, d, e, f)).collect() }).collect(),
    }
}

const fn wire_tier(t: loot::Tier) -> wire::Tier {
    match t {
        loot::Tier::Wood => wire::Tier::Wood,
        loot::Tier::Stone => wire::Tier::Stone,
        loot::Tier::Iron => wire::Tier::Iron,
        loot::Tier::Diamond => wire::Tier::Diamond,
        loot::Tier::Netherite => wire::Tier::Netherite,
    }
}

const fn wire_tool(t: loot::Tool) -> wire::Tool {
    match t {
        loot::Tool::Pickaxe => wire::Tool::Pickaxe,
        loot::Tool::Axe => wire::Tool::Axe,
        loot::Tool::Shovel => wire::Tool::Shovel,
        loot::Tool::Hoe => wire::Tool::Hoe,
    }
}

/// A model node as the interface's (the server turns it back: `weld_api/src/package.rs`, `wire`).
fn wire_node(n: loot::Node) -> wire::LootNode {
    use loot::{Count, Node, NodeBonus};
    use wire::LootNode as W;
    match n {
        Node::Loot { rules, explosion_proof } => W::Loot(wire::LootBody { rules, explosion_proof }),
        Node::Branches { arms, otherwise } => W::Branches(wire::Branches { arms, otherwise }),
        Node::Item { item, count, bonus } => W::Item(wire::ItemDrop {
            item,
            count: match count {
                Count::Fixed(n) => wire::Count::Fixed(n),
                Count::Range(a, b) => wire::Count::Range((a, b)),
            },
            bonus: match bonus {
                NodeBonus::None => wire::Bonus::None,
                NodeBonus::Ore => wire::Bonus::Ore,
                NodeBonus::Uniform(m) => wire::Bonus::Uniform(m),
            },
        }),
        Node::Chance(p, l) => W::Chance((p, l)),
        Node::ChanceByLevel(enchantment, chances, then) => W::ChanceByLevel(wire::ChanceByLevel { enchantment, chances, then }),
        Node::Pick(list) => W::Pick(list),
        Node::Like(b) => W::Like(b),
        // Only the server builds file tables (`Loot::file`); a mod's `Loot` never holds one.
        Node::File(_) => unreachable!("a mod's loot never holds a data file's table"),
        Node::Nested(l) => W::Nested(l),
        Node::CorrectTool => W::CorrectTool,
        Node::SilkTouch => W::SilkTouch,
        Node::Shears => W::Shears,
        Node::Enchantment(id, min, max) => W::Enchantment(wire::EnchantmentLevels { id, min, max }),
        Node::Tool(i) => W::Tool(i),
        Node::ToolTag(t) => W::ToolTag(t),
        Node::ToolTier(t) => W::ToolTier(wire_tier(t)),
        Node::RandomChance(p) => W::RandomChance(p),
        Node::All(list) => W::All(list),
        Node::Any(list) => W::Any(list),
        Node::Not(c) => W::Not(c),
        // Sent as an empty `pick` at a position listed apart (`change_drops`).
        Node::Current => W::Pick(Vec::new()),
    }
}

const fn model_tier(t: wire::Tier) -> loot::Tier {
    match t {
        wire::Tier::Wood => loot::Tier::Wood,
        wire::Tier::Stone => loot::Tier::Stone,
        wire::Tier::Iron => loot::Tier::Iron,
        wire::Tier::Diamond => loot::Tier::Diamond,
        wire::Tier::Netherite => loot::Tier::Netherite,
    }
}

/// A block of any mod or of vanilla, as `blocks().each` hands it over.
#[derive(Debug, Clone)]
pub struct OtherBlock {
    key: String,
    tier: Option<loot::Tier>,
}

impl OtherBlock {
    /// Its id, as "minecraft:gold_ore".
    #[must_use]
    pub fn key(&self) -> String {
        self.key.clone()
    }
    /// Its name without the mod id, as "gold_ore".
    #[must_use]
    pub fn name(&self) -> String {
        self.key.split_once(':').map_or(self.key.as_str(), |(_, n)| n).to_owned()
    }
    /// The tool tier it needs to drop anything (`None` for a block any tool, or a hand, mines).
    #[must_use]
    pub const fn tier(&self) -> Option<loot::Tier> {
        self.tier
    }
}

/// The nodes of a change, and which of them stand for `Loot::current()`.
fn changed_loot(loot: &loot::Loot) -> (Vec<host::LootNode>, Vec<u32>) {
    let nodes = loot.to_nodes();
    let current = (0u32..).zip(&nodes).filter(|(_, n)| matches!(n, loot::Node::Current)).map(|(i, _)| i).collect();
    (nodes.into_iter().map(wire_node).collect(), current)
}

/// What `change_drops` takes: an `OtherBlock` or a block id.
pub trait BlockName {
    fn block_key(&self) -> String;
}
impl BlockName for &OtherBlock {
    fn block_key(&self) -> String {
        self.key()
    }
}
impl BlockName for &str {
    fn block_key(&self) -> String {
        (*self).to_owned()
    }
}
impl BlockName for String {
    fn block_key(&self) -> String {
        self.clone()
    }
}

type EachFn = std::sync::Arc<dyn Fn(&mut Registrar, &OtherBlock) + Send + Sync>;

thread_local! {
    /// The mod's `blocks().each` handlers, by number.
    static EACH: std::cell::RefCell<Vec<EachFn>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `reg.blocks()`: which blocks an `each` goes through.
pub struct Blocks<'r> {
    _reg: &'r mut Registrar,
    tag: Option<String>,
}

impl Blocks<'_> {
    /// Only blocks with this tag, as "c:ores".
    #[must_use]
    pub fn with_tag(mut self, tag: &str) -> Self {
        self.tag = Some(tag.to_owned());
        self
    }
    /// Runs `f` for each block, at the end of registration (after every mod's `register`), with the
    /// registrar open: it may register items and change drops, not register blocks.
    pub fn each(self, f: impl Fn(&mut Registrar, &OtherBlock) + Send + Sync + 'static) {
        let n = EACH.with_borrow_mut(|v| {
            v.push(std::sync::Arc::new(f));
            u32::try_from(v.len() - 1).expect("fewer than 4 billion handlers")
        });
        host::blocks_each(self.tag.as_deref(), n);
    }
}

#[doc(hidden)]
pub fn __call_each(n: u32, block: host::OtherBlock) {
    let f = EACH.with_borrow(|v| v.get(n as usize).cloned());
    let f = f.unwrap_or_else(|| panic!("the server asked for `each` handler {n}, which this mod never registered"));
    let block = OtherBlock { key: block.key, tier: block.tier.map(model_tier) };
    f(&mut Registrar::__new(), &block);
}

/// An item being built; see `Registrar::item`.
#[must_use = "finish the item with .register()"]
pub struct ItemBuilder {
    inner: host::ItemBuilder,
    gear: gear::GearSpec,
}

impl ItemBuilder {
    gear::words::gear_words!(gear_spec);

    fn gear_spec(&mut self) -> &mut gear::GearSpec {
        &mut self.gear
    }

    /// The vanilla item to start from (stack size, food, tool, ...). Required.
    pub fn copy_of(self, key: &str) -> Self {
        self.inner.copy_of(key);
        self
    }
    /// The vanilla item clients without the mod are shown. Defaults to `copy_of`.
    pub fn looks_like(self, key: &str) -> Self {
        self.inner.looks_like(key);
        self
    }
    /// The name players see.
    pub fn name(self, display: &str) -> Self {
        self.inner.name(display);
        self
    }
    /// The model players with Weld Client see it as (`"ore_pieces:item/piece"`, or a vanilla one); the
    /// bundle writes the item's definition unless the mod ships `assets/<mod>/items/<name>.json`.
    pub fn model(self, key: &str) -> Self {
        self.inner.model(key);
        self
    }
    /// How many fit in a stack (1 to 99).
    pub fn stack_size(self, count: u32) -> Self {
        self.inner.stack_size(count);
        self
    }
    /// Wears out after this many uses; it then stacks to 1, as any item with durability (vanilla's rule).
    pub fn durability(self, uses: u32) -> Self {
        self.inner.durability(uses);
        self
    }
    /// Eaten for this much food and saturation (vanilla's bread: 5 and 0.6), as any food, unless `copy_of`
    /// is eaten its own way already.
    pub fn food(self, nutrition: u32, saturation: f32) -> Self {
        self.inner.food(nutrition, saturation);
        self
    }
    /// Lava and fire don't destroy it when dropped, as netherite.
    pub fn fire_resistant(self) -> Self {
        self.inner.fire_resistant();
        self
    }
    /// Changes an attribute of whoever wears or holds it: `.modifier("minecraft:max_health", Change::Add, 4.0, WornIn::Head)`.
    /// The mod's own attribute, vanilla's, or another mod's by name. As often as needed, on top of `copy_of`'s own.
    pub fn modifier(self, attribute: impl AsRef<str>, how: attributes::Change, amount: f64, worn_in: attributes::WornIn) -> Self {
        self.inner.modifier(attribute.as_ref(), attributes::how(how), amount, attributes::worn_in(worn_in));
        self
    }
    /// It's an armor trim material: `.trim_material("example_gems:ruby")` for `data/example_gems/trim_material/ruby.json`,
    /// which may be `{}`, with its eight colours in `textures/palettes/trim/ruby.png` (step9g.md).
    pub fn trim_material(self, name: &str) -> Self {
        self.inner.trim_material(name);
        self
    }
    /// A jukebox plays it: `.plays(tune)` with a sound registered before is all it takes (Weld makes the song, as long as
    /// the `.ogg`), or name a song of `data/<mod id>/jukebox_song`.
    pub fn plays(self, song: impl AsRef<str>) -> Self {
        self.inner.plays(song.as_ref());
        self
    }
    /// The banner patterns it gives in a loom: a tag, `"#example_gems:pattern_item/gem"`, or one pattern of
    /// `data/<mod id>/banner_pattern` by name.
    pub fn banner_patterns(self, patterns: &str) -> Self {
        self.inner.banner_patterns(patterns);
        self
    }
    /// It places this block, though it has a name of its own, as seeds do: `reg.item("tomato_seeds").copy_of("minecraft:wheat_seeds")
    /// .places(tomatoes)`. The block needs no `block_item` then.
    pub fn places(self, block: ModBlock) -> Self {
        self.inner.places(block.0);
        self
    }
    /// It's worn in an extra slot: `.extra_slot("ring", |w| w.modifier("minecraft:max_health", Change::Add, 4.0))`. A right-click puts it on. One of
    /// the eight agreed names (see `Registrar::extra_slot`), one of the mod's own, or another mod's as `"gems:socket"`.
    pub fn extra_slot(self, slot: &str, how: impl FnOnce(worn::WornBuilder) -> worn::WornBuilder) -> Self {
        self.inner.extra_slot(slot, &how(worn::WornBuilder::default()).parts());
        self
    }
    /// It holds an inventory, a bag: a right-click opens this screen, and what's put in its slots and bars stays in the item, wherever it
    /// goes. `on_button` works as in a block's screen. Bags stack to 1, and don't go into each other, shulker boxes or bundles.
    /// `player.open_held(hand)`, `.open_worn("back")` and `.stow(item)` work with it from code, and `held.kept()` tells what's in it. One
    /// with an `extra_slot` too is put on by a right-click while sneaking.
    pub fn keeps(self, menu: menus::ModMenu) -> Self {
        self.inner.keeps(menu.0);
        self
    }
    /// A right-click throws it: `.throws(|t| t.speed(2.0).damage(4.0).on_hit(|ev| ..))`. It flies and falls as a snowball, looks like the
    /// item, and one is used up. `player.throw(Item::new("gems:dart"))` throws one from code, any entity can. Start from `minecraft:snowball`,
    /// or from anything that has no use of its own.
    pub fn throws(self, how: impl FnOnce(thrown::ThrowBuilder) -> thrown::ThrowBuilder) -> Self {
        self.inner.throws(&how(thrown::ThrowBuilder::default()).parts());
        self
    }
    /// Adds the item.
    pub fn register(self) -> ModItem {
        if self.gear != gear::GearSpec::default() {
            self.inner.gear(&gear::parts(self.gear));
        }
        ModItem(self.inner.register())
    }
}

/// An item to give, drop or put somewhere: `Item::new("gems:wand").count(2).with(&charge, 100)`. The name may have components, as
/// `/give` takes it.
#[derive(Debug, Clone)]
#[must_use = "give it, drop it or put it in a slot"]
pub struct Item(pub(crate) host_hooks::NewItem);

impl Item {
    /// One of `name`, `"minecraft:stick"` or a mod's own (`Registrar::item`'s).
    pub fn new(name: impl AsRef<str>) -> Self {
        Self(host_hooks::NewItem { name: name.as_ref().to_owned(), count: 1, values: Vec::new() })
    }
    /// How many.
    pub fn count(mut self, count: i32) -> Self {
        self.0.count = count;
        self
    }
    /// With a value.
    pub fn with<T: serde::Serialize + serde::de::DeserializeOwned>(mut self, data: &saved::ItemData<T>, value: T) -> Self {
        self.0.values.extend(data.bytes(&value).map(|bytes| (data.key().to_owned(), bytes)));
        self
    }
}

/// Saved data (api.md 9c): values kept across restarts per player, world and server, as JSON (`serde`). The
/// same as woven: declared in `register` (`Registrar::player_data`), applied with the hook's world changes.
pub mod saved {
    use std::marker::PhantomData;

    use serde::Serialize;
    use serde::de::DeserializeOwned;

    use super::hooks::World;
    use super::host_hooks as host;

    fn decode<T: DeserializeOwned>(key: &str, bytes: &[u8]) -> Option<T> {
        match serde_json::from_slice(bytes) {
            Ok(v) => Some(v),
            Err(e) => {
                super::log::warn(&format!("saved data `{key}` doesn't read as its type any more ({e}): treated as unset, kept until it's set"));
                None
            }
        }
    }

    fn encode<T: Serialize>(key: &str, value: &T) -> Option<Vec<u8>> {
        serde_json::to_vec(value).map_err(|e| super::log::error(&format!("saved data `{key}` couldn't be written as JSON ({e}): not changed"))).ok()
    }

    /// `f` on the decoded value, then the change to keep: `Some(Some)` to set, `Some(None)` to remove, `None`
    /// to leave it (unchanged, or undecodable and left unset).
    fn update<T: Serialize + DeserializeOwned, R>(key: &str, old: Option<Vec<u8>>, f: impl FnOnce(&mut Option<T>) -> R) -> (R, Option<Option<Vec<u8>>>) {
        let mut value = old.as_deref().and_then(|b| decode(key, b));
        let undecodable = old.is_some() && value.is_none();
        let out = f(&mut value);
        let change = match value {
            Some(v) => encode(key, &v).map(Some),
            None if !undecodable && old.is_some() => Some(None),
            None => None,
        };
        (out, change)
    }

    macro_rules! handle {
        ($name:ident, $doc:literal) => {
            #[doc = $doc]
            pub struct $name<T> {
                key: &'static str,
                _value: PhantomData<fn() -> T>,
            }
            impl<T> Clone for $name<T> {
                fn clone(&self) -> Self {
                    *self
                }
            }
            impl<T> Copy for $name<T> {}
            impl<T> $name<T> {
                pub(crate) const fn new(key: &'static str) -> Self {
                    Self { key, _value: PhantomData }
                }
            }
        };
    }

    handle!(PlayerData, "A value kept per player (`Registrar::player_data`), by the player's id.");
    handle!(WorldData, "A value kept per world (`Registrar::world_data`).");
    handle!(ServerData, "A value kept for the whole server (per domain: `Registrar::server_data`).");
    handle!(ChunkData, "A value kept per chunk (`Registrar::chunk_data`), by any position in it.");
    handle!(BlockData, "A value kept per block (`Registrar::block_data`): it goes when the block there changes.");
    handle!(EntityData, "A value kept with a creature or any other entity (`Registrar::entity_data`): it goes when the entity does; a player's stays, per domain.");

    handle!(ItemData, "A value kept on an item (`Registrar::item_data`): it goes where the item goes.");

    /// The same four methods for a value at a position: `$get` and `$set` are the world's calls.
    macro_rules! at_pos {
        ($name:ident, $get:ident, $set:ident, $what:literal) => {
            impl<T: Serialize + DeserializeOwned> $name<T> {
                #[doc = concat!("The ", $what, "'s value; `None` when unset or its chunk isn't loaded.")]
                #[must_use]
                pub fn get(&self, world: &World, pos: super::hooks::Pos) -> Option<T> {
                    decode(self.key, &world.0.$get(super::hooks::host_pos(pos), self.key)?)
                }
                #[doc = concat!("Sets the ", $what, "'s value (skipped, with a warning, where the chunk isn't loaded).")]
                pub fn set(&self, world: &World, pos: super::hooks::Pos, value: T) {
                    if let Some(bytes) = encode(self.key, &value) {
                        world.0.$set(super::hooks::host_pos(pos), self.key, Some(&bytes));
                    }
                }
                #[doc = concat!("Removes the ", $what, "'s value.")]
                pub fn remove(&self, world: &World, pos: super::hooks::Pos) {
                    world.0.$set(super::hooks::host_pos(pos), self.key, None);
                }
                #[doc = concat!("Reads, changes and keeps the ", $what, "'s value.")]
                pub fn update<R>(&self, world: &World, pos: super::hooks::Pos, f: impl FnOnce(&mut Option<T>) -> R) -> R {
                    let at = super::hooks::host_pos(pos);
                    let (out, change) = update(self.key, world.0.$get(at, self.key), f);
                    if let Some(change) = change {
                        world.0.$set(at, self.key, change.as_deref());
                    }
                    out
                }
            }
        };
    }

    at_pos!(ChunkData, chunk_data, set_chunk_data, "chunk");
    at_pos!(BlockData, block_data, set_block_data, "block");

    impl<T: Serialize + DeserializeOwned> ItemData<T> {
        /// The item's value; `None` when unset.
        #[must_use]
        pub fn get(&self, item: &super::hooks::Held) -> Option<T> {
            decode(self.key, &item.0.data(self.key)?)
        }
        /// Sets the value of an item in a hand (all of the stack), when the hook returns. For a slot's: `set_value` of the block or screen.
        pub fn set(&self, item: &super::hooks::Held, value: T) {
            if let Some(bytes) = encode(self.key, &value) {
                item.0.set_data(self.key, Some(&bytes));
            }
        }
        /// Removes it.
        pub fn remove(&self, item: &super::hooks::Held) {
            item.0.set_data(self.key, None);
        }
        /// Reads, changes and keeps the item's value (`None` when unset; leave it `None` to remove it).
        pub fn update<R>(&self, item: &super::hooks::Held, f: impl FnOnce(&mut Option<T>) -> R) -> R {
            let (out, change) = update(self.key, item.0.data(self.key), f);
            if let Some(change) = change {
                item.0.set_data(self.key, change.as_deref());
            }
            out
        }
        pub(crate) fn bytes(&self, value: &T) -> Option<Vec<u8>> {
            encode(self.key, value)
        }
        pub(crate) const fn key(&self) -> &'static str {
            self.key
        }
    }

    impl<T: Serialize + DeserializeOwned> EntityData<T> {
        /// The entity's value; `None` when unset.
        #[must_use]
        pub fn get(&self, entity: &super::events_ii::EntityView) -> Option<T> {
            decode(self.key, &host::entity_data(&entity.uuid(), self.key)?)
        }
        /// Sets the entity's value.
        pub fn set(&self, entity: &super::events_ii::EntityView, value: T) {
            if let Some(bytes) = encode(self.key, &value) {
                host::set_entity_data(&entity.uuid(), self.key, Some(&bytes));
            }
        }
        /// Removes the entity's value.
        pub fn remove(&self, entity: &super::events_ii::EntityView) {
            host::set_entity_data(&entity.uuid(), self.key, None);
        }
        /// Reads, changes and keeps the entity's value (`None` when unset; leave it `None` to remove it).
        pub fn update<R>(&self, entity: &super::events_ii::EntityView, f: impl FnOnce(&mut Option<T>) -> R) -> R {
            let id = entity.uuid();
            let (out, change) = update(self.key, host::entity_data(&id, self.key), f);
            if let Some(change) = change {
                host::set_entity_data(&id, self.key, change.as_deref());
            }
            out
        }
    }

    impl<T: Serialize + DeserializeOwned> PlayerData<T> {
        /// The player's value; `None` when unset or the player isn't online.
        #[must_use]
        pub fn get(&self, player_id: &str) -> Option<T> {
            decode(self.key, &host::player_data(player_id, self.key)?)
        }
        /// Sets the player's value; nothing if they aren't online.
        pub fn set(&self, player_id: &str, value: T) {
            if let Some(bytes) = encode(self.key, &value) {
                host::set_player_data(player_id, self.key, Some(&bytes));
            }
        }
        /// Removes the player's value.
        pub fn remove(&self, player_id: &str) {
            host::set_player_data(player_id, self.key, None);
        }
        /// Reads, changes and keeps the player's value (`None` when unset; leave it `None` to remove it).
        pub fn update<R>(&self, player_id: &str, f: impl FnOnce(&mut Option<T>) -> R) -> Option<R> {
            let (out, change) = update(self.key, host::player_data(player_id, self.key), f);
            if let Some(change) = change {
                host::set_player_data(player_id, self.key, change.as_deref());
            }
            Some(out)
        }
    }

    impl<T: Serialize + DeserializeOwned> WorldData<T> {
        /// The world's value.
        #[must_use]
        pub fn get(&self, world: &World) -> Option<T> {
            decode(self.key, &world.0.data(self.key)?)
        }
        /// Sets the world's value.
        pub fn set(&self, world: &World, value: T) {
            if let Some(bytes) = encode(self.key, &value) {
                world.0.set_data(self.key, Some(&bytes));
            }
        }
        /// Removes the world's value.
        pub fn remove(&self, world: &World) {
            world.0.set_data(self.key, None);
        }
        /// Reads, changes and keeps the world's value.
        pub fn update<R>(&self, world: &World, f: impl FnOnce(&mut Option<T>) -> R) -> R {
            let (out, change) = update(self.key, world.0.data(self.key), f);
            if let Some(change) = change {
                world.0.set_data(self.key, change.as_deref());
            }
            out
        }
    }

    impl<T: Serialize + DeserializeOwned> ServerData<T> {
        /// The server's value (the domain of `world`).
        #[must_use]
        pub fn get(&self, world: &World) -> Option<T> {
            decode(self.key, &world.0.server_data(self.key)?)
        }
        /// Sets the server's value.
        pub fn set(&self, world: &World, value: T) {
            if let Some(bytes) = encode(self.key, &value) {
                world.0.set_server_data(self.key, Some(&bytes));
            }
        }
        /// Removes the server's value.
        pub fn remove(&self, world: &World) {
            world.0.set_server_data(self.key, None);
        }
        /// Reads, changes and keeps the server's value.
        pub fn update<R>(&self, world: &World, f: impl FnOnce(&mut Option<T>) -> R) -> R {
            let (out, change) = update(self.key, world.0.server_data(self.key), f);
            if let Some(change) = change {
                world.0.set_server_data(self.key, change.as_deref());
            }
            out
        }
    }
}

pub mod log {
    use super::host_log::{Level, log};

    pub fn error(message: &str) {
        log(Level::Error, message);
    }
    pub fn warn(message: &str) {
        log(Level::Warn, message);
    }
    pub fn info(message: &str) {
        log(Level::Info, message);
    }
    pub fn debug(message: &str) {
        log(Level::Debug, message);
    }
}

/// Exports the mod's `register` function. Woven into the server, this does nothing (Weld calls
/// `register` directly).
#[macro_export]
macro_rules! export {
    ($register:path) => {
        #[doc(hidden)]
        struct __WeldMod;
        impl $crate::bindings::Guest for __WeldMod {
            fn register() {
                let mut reg = $crate::Registrar::__new();
                $crate::settings::__registering(|| $register(&mut reg));
            }
            fn call_used(hook: u32, ctx: &$crate::bindings::weld::api::hooks::UseContext) -> $crate::bindings::Used {
                $crate::hooks::__call_used(hook, ctx)
            }
            fn call_drops(hook: u32, ctx: &$crate::bindings::weld::api::hooks::DropsContext) -> $crate::bindings::Drops {
                $crate::hooks::__call_drops(hook, ctx)
            }
            fn call_placed_as(hook: u32, ctx: &$crate::bindings::weld::api::hooks::PlacingContext) -> Option<$crate::bindings::weld::api::hooks::BlockState> {
                $crate::hooks::__call_placed_as(hook, ctx)
            }
            fn call_placed(hook: u32, ctx: &$crate::bindings::weld::api::hooks::PlacedContext) {
                $crate::hooks::__call_placed(hook, ctx)
            }
            fn call_neighbor_changed(hook: u32, ctx: &$crate::bindings::weld::api::hooks::NeighborContext) {
                $crate::hooks::__call_neighbor_changed(hook, ctx)
            }
            fn call_tick(hook: u32, random: bool, ctx: &$crate::bindings::weld::api::hooks::TickContext) {
                $crate::hooks::__call_tick(hook, random, ctx)
            }
            fn call_random_ticks(ticks: ::std::vec::Vec<(u32, $crate::bindings::weld::api::hooks::TickContext)>) {
                $crate::hooks::__call_random_ticks(ticks)
            }
            fn call_block_ticks(ticks: ::std::vec::Vec<(u32, $crate::bindings::weld::api::hooks::BlockContext)>) {
                $crate::hooks::__call_block_ticks(ticks)
            }
            fn call_ticks(ticks: ::std::vec::Vec<$crate::bindings::weld::api::hooks::Tick>) {
                $crate::hooks::__call_ticks(ticks)
            }
            fn call_working_blocks(ticks: ::std::vec::Vec<$crate::bindings::weld::api::hooks::BlockTick>) {
                $crate::hooks::__call_working_blocks(ticks)
            }
            fn call_block_break(hook: u32, ev: &$crate::bindings::weld::api::hooks::BreakEvent) -> $crate::bindings::weld::api::hooks::Verdict {
                $crate::events::__call_block_break(hook, ev)
            }
            fn call_block_broken(hook: u32, ev: &$crate::bindings::weld::api::hooks::BrokenEvent) {
                $crate::events::__call_block_broken(hook, ev)
            }
            fn call_block_placed(hook: u32, ev: &$crate::bindings::weld::api::hooks::PlacedEvent) {
                $crate::events::__call_block_placed(hook, ev)
            }
            fn call_player_joined(hook: u32, ev: &$crate::bindings::weld::api::hooks::JoinedEvent) {
                $crate::events::__call_player_joined(hook, ev)
            }
            fn call_player_left(hook: u32, ev: &$crate::bindings::weld::api::hooks::LeftEvent) {
                $crate::events::__call_player_left(hook, ev)
            }
            fn call_loot(hook: u32, ev: &$crate::bindings::weld::api::hooks::LootEvent) {
                $crate::events::__call_loot(hook, ev)
            }
            fn call_each(hook: u32, block: $crate::bindings::weld::api::registrar::OtherBlock) {
                $crate::settings::__registering(|| $crate::__call_each(hook, block))
            }
            fn call_menu_button(hook: u32, button: ::std::string::String, ctx: &$crate::bindings::weld::api::hooks::MenuContext) {
                $crate::menus::__call_button(hook, &button, ctx)
            }
            fn call_menu_tick(hook: u32, ctx: &$crate::bindings::weld::api::hooks::MenuContext) {
                $crate::menus::__call_tick(hook, ctx)
            }
            fn call_key(hook: u32, ctx: &$crate::bindings::weld::api::hooks::KeyContext) {
                $crate::keys::__call_key(hook, ctx)
            }
            fn call_effect(hook: u32, ctx: &$crate::bindings::weld::api::hooks::EffectContext) {
                $crate::effects::__call_effect(hook, ctx)
            }
            fn call_worn(hook: u32, ctx: &$crate::bindings::weld::api::hooks::WornContext) {
                $crate::worn::__call_worn(hook, ctx)
            }
            fn call_can_wear(hook: u32, ctx: &$crate::bindings::weld::api::hooks::WornContext) -> bool {
                $crate::worn::__call_can_wear(hook, ctx)
            }
            fn call_mob_tick(hook: u32, ctx: &$crate::bindings::weld::api::hooks::MobContext) {
                $crate::mobs::__call_tick(hook, ctx)
            }
            fn call_mob_use(hook: u32, ctx: &$crate::bindings::weld::api::hooks::MobUseContext) -> bool {
                $crate::mobs::__call_use(hook, ctx)
            }
            fn call_client_message(hook: u32, data: ::std::vec::Vec<u8>, ctx: &$crate::bindings::weld::api::hooks::MessageContext) {
                $crate::messages::__call_client_message(hook, &data, ctx)
            }
            fn call_found(hook: u32, what: ::std::string::String, found: ::std::option::Option<($crate::bindings::weld::api::hooks::Pos, ::std::string::String)>, ctx: &$crate::bindings::weld::api::hooks::MessageContext) {
                $crate::asking::__call_found(hook, what, found, ctx)
            }
            fn call_happening(hook: u32, ev: &$crate::bindings::weld::api::hooks::Happening) -> $crate::bindings::weld::api::hooks::Verdict {
                $crate::happenings::__call_happening(hook, ev)
            }
            fn call_entity_damage(hook: u32, ev: &$crate::bindings::weld::api::hooks::DamageEvent) -> $crate::bindings::weld::api::hooks::Verdict {
                $crate::events_ii::__call_entity_damage(hook, ev)
            }
            fn call_entity_damaged(hook: u32, ev: &$crate::bindings::weld::api::hooks::HurtEvent) {
                $crate::events_ii::__call_entity_damaged(hook, ev)
            }
            fn call_entity_death(hook: u32, ev: &$crate::bindings::weld::api::hooks::HurtEvent) {
                $crate::events_ii::__call_entity_death(hook, ev)
            }
            fn apply_settings(values: ::std::vec::Vec<(u32, ::std::string::String, bool)>) -> ::std::vec::Vec<::std::result::Result<::std::string::String, ::std::string::String>> {
                $crate::settings::__apply(&values)
            }
            fn call_setting_changed(hook: u32, ev: &$crate::bindings::weld::api::hooks::ServerEvent) {
                $crate::settings::__call_changed(hook, ev)
            }
            fn call_server_tick(hook: u32, ev: &$crate::bindings::weld::api::hooks::ServerEvent) {
                $crate::events_ii::__call_server(0, hook, ev)
            }
            fn call_server_started(hook: u32, ev: &$crate::bindings::weld::api::hooks::ServerEvent) {
                $crate::events_ii::__call_server(1, hook, ev)
            }
            fn call_server_stopping(hook: u32, ev: &$crate::bindings::weld::api::hooks::ServerEvent) {
                $crate::events_ii::__call_server(2, hook, ev)
            }
            fn call_use(hook: u32, ev: &$crate::bindings::weld::api::hooks::UseEvent) -> $crate::bindings::weld::api::hooks::UseVerdict {
                $crate::events_ii::__call_use(hook, ev)
            }
            fn call_chat(hook: u32, ev: &$crate::bindings::weld::api::hooks::ChatEvent) -> $crate::bindings::weld::api::hooks::Verdict {
                $crate::events_ii::__call_chat(hook, ev)
            }
            fn call_player_tick(hook: u32, ev: &$crate::bindings::weld::api::hooks::PlayerEvent) {
                $crate::events_ii::__call_player(false, hook, ev)
            }
            fn call_player_respawned(hook: u32, ev: &$crate::bindings::weld::api::hooks::PlayerEvent) {
                $crate::events_ii::__call_player(true, hook, ev)
            }
            fn call_dimension_changed(hook: u32, ev: &$crate::bindings::weld::api::hooks::PlayerEvent, from: ::std::string::String, to: ::std::string::String) {
                $crate::events_ii::__call_dimension(hook, ev, from, to)
            }
            fn call_advancement(hook: u32, ev: &$crate::bindings::weld::api::hooks::PlayerEvent, name: ::std::string::String) {
                $crate::events_ii::__call_advancement(hook, ev, name)
            }
            fn call_command(hook: u32, cmd: &$crate::bindings::weld::api::hooks::CommandEvent) -> ::std::result::Result<i32, ::std::string::String> {
                $crate::commands::__call_command(hook, cmd)
            }
            fn call_suggest(hook: u32, ctx: &$crate::bindings::weld::api::hooks::SuggestContext) -> ::std::vec::Vec<::std::string::String> {
                $crate::commands::__call_suggest(hook, ctx)
            }
        }
        $crate::bindings::__export_world!(__WeldMod with_types_in $crate::bindings);
    };
}
