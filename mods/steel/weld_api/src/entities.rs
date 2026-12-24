//! What a mod does to an entity (design, step9g.md, "Using them"): `EntityView::hurt`, `heal`, `give_effect`, `change`, ..
//!
//! Everything is queued with the hook's world changes and done after it, in their order, by the entity's id: one that's
//! gone by then is left out. Hurting or healing can call other mods' hooks, each entered on its own; a chain that never
//! ends (two mods that answer damage with damage) stops at the queue's limit (bug G7).

use std::sync::Arc;

use steel_registry::attribute::AttributeRef;
use steel_registry::damage_type::DamageTypeRef;
use steel_registry::equipment::EquipmentSlot;
use steel_registry::item_stack::ItemStack;
use steel_registry::mob_effect::MobEffectRef;
use steel_registry::{REGISTRY, RegistryExt as _};
use steel_utils::Identifier;
use steel_utils::types::InteractionHand;
use uuid::Uuid;

use crate::entity::damage::DamageSource;
use crate::entity::SharedEntity;
use crate::world::World;

use super::attributes::Change;
use super::events_ii::EntityView;
use super::hooks::Hand;
use super::mob_code::{LookAt, Tell};
use super::mobs::Order;
use super::sounds::did_you_mean;
use super::values::Place;
use super::worn_code::Move;
use super::writes;

/// One change to an entity, names looked up.
pub(crate) enum Do {
    Effect { effect: MobEffectRef, ticks: i32, level: u32 },
    EndEffect(MobEffectRef),
    Heal(f32),
    Young(bool),
    Hurt { kind: DamageTypeRef, amount: f32, by: Option<Uuid> },
    Attribute { attribute: AttributeRef, name: String, to: Option<(Change, f64)>, lasting: bool },
    /// An advancement, or one condition of it, given or taken (`advancements`).
    Advancement { key: Identifier, part: Option<String>, give: bool },
    /// One of a mod's mob's animations, started or stopped (`mobs::play`).
    Play { animation: String, start: bool },
    /// An order for a mod's mob (`mob_code`).
    Tell(super::mob_code::Tell),
    /// To another dimension, or elsewhere in this one (`dimensions::send`).
    Send { dimension: String, to: super::dimensions::To },
    /// A value of the item in its hand or an extra slot, if it's still the one seen (`values`).
    Value { place: Place, seen: ItemStack, key: &'static str, value: Option<Vec<u8>> },
    /// Wear of it.
    WearOut { place: Place, n: i32 },
    /// Something put on or taken off a player's extra slot (`worn_code`).
    Worn { slot: String, what: Move },
    /// Items for a player.
    Give(ItemStack),
    /// The same, into their bags first.
    Stow(ItemStack),
    /// One of an item that's thrown, thrown by it, at somebody or where it looks (`thrown`).
    Throw(ItemStack, Option<Uuid>),
    /// Sits a player down on a block, or lays them down (`seats`), or gets them up.
    Sit(steel_utils::BlockPos, f64),
    Sleep(steel_utils::BlockPos),
    StandUp,
    /// Where a player comes back after death.
    Respawn(steel_utils::BlockPos),
    /// The rest (`asking`).
    More(super::asking::More),
}

/// The same with names, as the interface has it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Ask {
    Effect { effect: String, ticks: i32, level: u32 },
    EndEffect(String),
    Heal(f32),
    Young(bool),
    Hurt { kind: String, amount: f32, by: Option<String> },
    Attribute { attribute: String, name: String, to: Option<(Change, f64)>, lasting: bool },
    Advancement { name: String, part: Option<String>, give: bool },
    Play { animation: String, start: bool },
    WalkTo { to: super::hooks::Pos, speed: f64 },
    LookAt(String),
    LookAtPos(super::hooks::Pos),
    Attack(String),
    Stop,
    Send { dimension: String, to: super::dimensions::To },
    WearOut { hand: Hand, n: i32 },
    Give(super::values::Item),
    Stow(super::values::Item),
    Throw(super::values::Item, Option<String>),
    WearHeld { hand: Hand, slot: String },
    WearNew { slot: String, item: super::values::Item },
    TakeOff { slot: String, n: u32, destroy: bool },
    Sit(super::hooks::Pos, f64),
    Sleep(super::hooks::Pos),
    StandUp,
    Respawn(super::hooks::Pos),
    More(super::asking::More),
}

macro_rules! find {
    ($registry:ident, $name:expr, $what:literal) => {{
        let name: &str = $name;
        let all = &REGISTRY.$registry;
        name.parse::<Identifier>()
            .ok()
            .and_then(|id| all.by_key(&id))
            .ok_or_else(|| format!("\"{name}\" is not {}{}", $what, did_you_mean(name, all.iter().map(|(_, e)| &e.key))))
    }};
}

pub(crate) const fn game_hand(hand: Hand) -> InteractionHand {
    match hand {
        Hand::Main => InteractionHand::MainHand,
        Hand::Off => InteractionHand::OffHand,
    }
}

fn uuid(id: &str) -> Result<Uuid, String> {
    id.parse().map_err(|_| format!("\"{id}\" isn't an entity's id"))
}

impl Ask {
    pub(crate) fn look_up(self) -> Result<Do, String> {
        let number = |v: f32| if v.is_finite() && v >= 0.0 { Ok(v) } else { Err(format!("{v} isn't an amount")) };
        Ok(match self {
            Self::Effect { effect, ticks, level } => Do::Effect { effect: find!(mob_effects, &effect, "an effect")?, ticks, level },
            Self::EndEffect(effect) => Do::EndEffect(find!(mob_effects, &effect, "an effect")?),
            Self::Heal(amount) => Do::Heal(number(amount)?),
            Self::Young(young) => Do::Young(young),
            Self::Hurt { kind, amount, by } => {
                let by = by.map(|id| uuid(&id)).transpose()?;
                Do::Hurt { kind: find!(damage_types, &kind, "a kind of damage")?, amount: number(amount)?, by }
            }
            Self::Attribute { attribute, name, to, lasting } => {
                if to.is_some_and(|(_, amount)| !amount.is_finite()) {
                    return Err(format!("the change \"{name}\" isn't by a number"));
                }
                Do::Attribute { attribute: find!(attributes, &attribute, "an attribute")?, name, to, lasting }
            }
            Self::Advancement { name, part, give } => Do::Advancement { key: super::advancements::look_up(&name, part.as_deref())?, part, give },
            Self::Play { animation, start } => Do::Play { animation, start },
            Self::WalkTo { to, speed } => Do::Tell(Tell::walk_to(to, speed)?),
            Self::LookAt(id) => Do::Tell(Tell::Look(LookAt::Entity(uuid(&id)?))),
            Self::LookAtPos(pos) => Do::Tell(Tell::look_at_pos(pos)),
            Self::Attack(id) => Do::Tell(Tell::Attack(uuid(&id)?)),
            Self::Stop => Do::Tell(Tell::Stop),
            Self::Send { dimension, to } => Do::Send { dimension, to },
            Self::WearOut { hand, n } => Do::WearOut { place: Place::Hand(game_hand(hand)), n },
            Self::WearHeld { hand, slot } => Do::Worn { slot, what: Move::FromHand(game_hand(hand)) },
            Self::WearNew { slot, item } => Do::Worn { slot, what: Move::New(item.stack()?) },
            Self::TakeOff { slot, n, destroy } => Do::Worn { slot, what: if destroy { Move::Remove(n) } else { Move::TakeOff(n) } },
            Self::Give(item) => Do::Give(item.stack()?),
            Self::Stow(item) => Do::Stow(item.stack()?),
            Self::Throw(item, at) => {
                let stack = item.stack()?;
                super::thrown::check(&stack)?;
                Do::Throw(stack, at.map(|id| uuid(&id)).transpose()?)
            }
            Self::Sit(pos, height) => Do::Sit(pos.into(), if height.is_finite() { height } else { return Err("a seat's height is a number".to_owned()) }),
            Self::Sleep(pos) => Do::Sleep(pos.into()),
            Self::StandUp => Do::StandUp,
            Self::Respawn(pos) => Do::Respawn(pos.into()),
            Self::More(what) => Do::More(what.check()?),
        })
    }
}

/// Queues it for the entity; a wrong name is an error in the log.
pub(crate) fn ask(entity: &dyn crate::entity::Entity, what: Ask) {
    // Advancements wait for the player's tick anyway, so a hook that can't change the world (`on_loot`) may give them.
    if matches!(what, Ask::Advancement { .. }) && !writes::is_open() {
        match what.look_up() {
            Ok(Do::Advancement { key, part, give }) => super::advancements::ask_award(entity, key, part, give),
            Ok(_) => {}
            Err(why) => log::error!("[Weld API] no advancement is given: {why}"),
        }
        return;
    }
    if !writes::is_open() {
        let shown = format!("{what:?}");
        super::saved::warn_once("entity change outside a hook that may", || {
            format!("[Weld API] a hook that can't change the world asked for {shown}: nothing happens (in `on_entity_damage`, use `on_entity_damaged`)")
        });
        return;
    }
    let Some(world) = entity.level() else { return };
    match what.look_up() {
        Ok(what) => writes::queue(&world, writes::Change::Entity { id: entity.uuid(), what: Box::new(what) }),
        Err(why) => log::error!("[Weld API] an entity isn't changed: {why}"),
    }
}

/// An entity of `world`, by id.
pub(crate) fn find_in(world: &World, id: &Uuid) -> Option<SharedEntity> {
    if let Some(player) = world.players.get_by_uuid(id) {
        return Some(player as SharedEntity);
    }
    world.get_entity_by_uuid(id)
}

/// A player, by id, or an entity of any world of the server.
pub(crate) fn find(id: &str) -> Option<SharedEntity> {
    let id: Uuid = id.parse().ok()?;
    if let Some(player) = super::saved::find_player(&id) {
        return Some(player as SharedEntity);
    }
    super::saved::find_world(|w| w.get_entity_by_uuid(&id))
}

/// Does a queued change.
pub(crate) fn apply(world: &Arc<World>, owner: &str, id: &Uuid, what: Do) {
    let Some(entity) = find_in(world, id) else { return };
    if let Do::Advancement { key, part, give } = what {
        super::advancements::ask_award(entity.as_ref(), key, part, give);
        return;
    }
    if let Do::Play { animation, start } = what {
        if let Err(why) = super::mobs::play(world, entity.as_ref(), &animation, start) {
            log::error!("[Weld API] `{owner}`: no animation plays: {why}");
        }
        return;
    }
    if let Do::Tell(order) = what {
        if let Err(why) = super::mob_code::tell(world, entity.as_ref(), order) {
            super::saved::warn_once(&format!("{owner}: {why}"), || format!("[Weld API] `{owner}`: {why}"));
        }
        return;
    }
    if let Do::Send { dimension, to } = what {
        let sent = super::hooks::server().map_or_else(|| Err("no server runs".to_owned()), |s| super::dimensions::send(&s, &entity, &dimension, to));
        if let Err(why) = sent {
            log::error!("[Weld API] `{owner}`: {} isn't sent: {why}", entity.entity_type().key);
        }
        return;
    }
    if let Do::More(what) = what {
        super::asking::change(owner, &entity, what);
        return;
    }
    if let Do::Give(stack) = what {
        if let Some(player) = entity.as_player().filter(|_| !stack.is_empty()) {
            player.add_item_or_drop(stack, crate::player::player_inventory::Prediction::ServerOnly);
        }
        return;
    }
    if let Do::Stow(stack) = what {
        if let Some(player) = entity.as_player() {
            let rest = super::kept::bag::stow(player, stack);
            if !rest.is_empty() {
                player.add_item_or_drop(rest, crate::player::player_inventory::Prediction::ServerOnly);
            }
        }
        return;
    }
    if let Do::Throw(stack, at) = what {
        let at = at.and_then(|id| find_in(world, &id));
        if super::happenings::may_spawn()
            && let Err(why) = super::thrown::fly(world, &entity, &stack, at.as_ref())
        {
            super::saved::warn_once(&format!("{owner}: {why}"), || format!("[Weld API] `{owner}`: nothing is thrown: {why}"));
        }
        return;
    }
    if matches!(what, Do::StandUp) && entity.as_player().is_none() {
        entity.stop_riding();
        return;
    }
    if let Do::Sit(..) | Do::Sleep(_) | Do::StandUp | Do::Respawn(_) = what {
        let Some(player) = entity.as_player() else { return };
        match what {
            Do::Sit(pos, height) => super::seats::sit(player, pos, height),
            Do::Sleep(pos) => {
                if let Err(why) = super::seats::sleep(player, pos) {
                    super::saved::warn_once(&format!("{owner}: {why}"), || format!("[Weld API] `{owner}`: nobody sleeps: {why}"));
                }
            }
            Do::Respawn(pos) => super::seats::set_respawn(player, pos),
            _ => super::seats::stand_up(player),
        }
        return;
    }
    if let Do::Worn { slot, what } = what {
        if let Some(player) = entity.as_player() {
            super::worn_code::apply(player, &slot, what);
        }
        return;
    }
    if let Do::Value { place: Place::Worn(at), seen, key, value } = &what {
        if let Some(player) = entity.as_player() {
            super::worn::store(player).change(*at, |stack| super::values::apply(stack, seen, key, value.as_deref()));
        }
        return;
    }
    if let Do::WearOut { place: Place::Worn(at), n } = what {
        if let Some(player) = entity.as_player() {
            super::worn_code::wear_out(player, at, n);
        }
        return;
    }
    let Some(living) = entity.as_living_entity() else { return };
    let slot = |hand| if hand == InteractionHand::MainHand { EquipmentSlot::MainHand } else { EquipmentSlot::OffHand };
    match what {
        Do::Value { place: Place::Hand(hand), seen, key, value } => {
            living.with_equipment_slot_mut(slot(hand), &mut |stack| super::values::apply(stack, &seen, key, value.as_deref()));
        }
        Do::WearOut { place: Place::Hand(hand), n } if n > 0 => {
            let (free, mut broke) = (living.has_infinite_materials(), None);
            living.with_equipment_slot_mut(slot(hand), &mut |stack| {
                let item = stack.item;
                if stack.hurt_and_break(n, free) {
                    broke = Some(item);
                }
            });
            if let Some(item) = broke {
                living.on_equipped_item_broken(item, slot(hand));
            }
        }
        Do::Effect { effect, ticks, level } => {
            // Levels count from 1, as players see them; below 0 ticks is for good.
            let amplifier = i32::try_from(level.clamp(1, 256) - 1).unwrap_or(0);
            super::effects::give(world, living, effect, ticks, amplifier);
        }
        Do::EndEffect(effect) => {
            living.remove_mob_effect(effect);
        }
        Do::Heal(amount) => living.heal(amount),
        Do::Young(young) => {
            if let Some(ageable) = entity.as_ageable_mob().filter(|a| crate::entity::AgeableMob::is_baby(*a) != young) {
                ageable.set_age(if young { ageable.get_baby_start_age() } else { 0 });
            }
        }
        Do::Hurt { kind, amount, by } => {
            let source = match by.and_then(|id| find_in(world, &id)) {
                Some(by) => DamageSource::direct(kind, by),
                None => DamageSource::environment(kind),
            };
            entity.hurt(world, &source, amount);
        }
        Do::Attribute { attribute, name, to, lasting } => super::attributes::change(living, owner, attribute, &name, to, lasting),
        Do::Value { .. } | Do::Worn { .. } | Do::WearOut { .. } | Do::Advancement { .. } | Do::Play { .. } | Do::Tell(_) | Do::Send { .. } | Do::Give(_) | Do::Stow(_) | Do::Throw(..) | Do::Sit(..) | Do::Sleep(_) | Do::StandUp | Do::Respawn(_) | Do::More(_) => {}
    }
}

/// A kind `World::spawn` can make.
pub(crate) fn summonable(name: &str) -> Result<steel_registry::entity_type::EntityTypeRef, String> {
    let kind = find!(entity_types, name, "a kind of entity")?;
    if kind.summonable && crate::entity::ENTITIES.has_factory(kind) { Ok(kind) } else { Err(format!("this server can't make a \"{name}\"")) }
}

/// Puts a new one on the ground of a block, turned any way, as a mob a mod calls.
pub(crate) fn spawn(world: &Arc<World>, owner: &str, pos: steel_utils::BlockPos, kind: steel_registry::entity_type::EntityTypeRef) {
    use crate::entity::{EntitySpawnError, EntitySpawnPlacement, EntitySpawnReason, EntitySpawnRequest, spawn_entity};
    let request = EntitySpawnRequest {
        entity_type: kind,
        placement: EntitySpawnPlacement::Block { pos, try_move_down: false, moved_up: false },
        reason: EntitySpawnReason::MobSummoned,
        finalize_spawn: true,
        play_ambient_sound: false,
        item_stack: None,
        user_is_operator: false,
    };
    match super::happenings::from_mod(|| spawn_entity(world, request)) {
        Ok(_) | Err(EntitySpawnError::Peaceful) => {}
        Err(e) => log::warn!("[Weld API] `{owner}`: no {} at {} {} {}: {e:?}", kind.key, pos.x(), pos.y(), pos.z()),
    }
}

/// An effect an entity has: its level (from 1) and the ticks left (below 0: for good).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectLeft {
    pub level: u32,
    pub ticks: i32,
}

/// What mods told players in tests. For all threads: any test's tick may answer another's search.
#[cfg(test)]
static SAID: std::sync::Mutex<Vec<(Uuid, String)>> = std::sync::Mutex::new(Vec::new());

/// Notes a line a mod tells a player, for tests.
#[cfg(test)]
pub(crate) fn note(player: &crate::player::Player, message: &str) {
    super::lock(&SAID).push((player.gameprofile.id(), message.to_owned()));
}

/// What a player was told since it was last asked.
#[cfg(test)]
pub(crate) fn said_to(player: &crate::player::Player) -> Vec<String> {
    let id = player.gameprofile.id();
    super::lock(&SAID).extract_if(.., |(to, _)| *to == id).map(|(_, line)| line).collect()
}

/// A line of chat for a player, or one above their hotbar.
pub(crate) fn tell(entity: &dyn crate::entity::Entity, message: &str, above_hotbar: bool) {
    if let Some(player) = entity.as_player() {
        #[cfg(test)]
        note(player, message);
        let content = text_components::TextComponent::plain(message.to_owned());
        player.send_packet(steel_protocol::packets::game::CSystemChat { content, overlay: above_hotbar });
    }
}

impl EntityView<'_> {
    /// Sends a player a chat message; nothing for anyone else.
    pub fn tell(&self, message: &str) {
        tell(self.entity(), message, false);
    }
    /// Shows a player a line above their hotbar, for a moment (again and again to keep it there); nothing for anyone else.
    pub fn show_above_hotbar(&self, message: &str) {
        tell(self.entity(), message, true);
    }
    fn ask(&self, what: Ask) {
        ask(self.entity(), what);
    }

    /// The value of an attribute, the mod's own (`Registrar::attribute`) or a name such as `"minecraft:max_health"`, with
    /// everything that changes it. `None` for an entity that doesn't have it.
    #[must_use]
    pub fn attribute(&self, attribute: impl AsRef<str>) -> Option<f64> {
        let found = attribute.as_ref().parse::<Identifier>().ok().and_then(|id| REGISTRY.attributes.by_key(&id))?;
        self.entity().as_living_entity()?.attributes().lock().get_value(found)
    }
    /// An effect it has now, `"minecraft:speed"`.
    #[must_use]
    pub fn effect(&self, effect: impl AsRef<str>) -> Option<EffectLeft> {
        let found = effect.as_ref().parse::<Identifier>().ok().and_then(|id| REGISTRY.mob_effects.by_key(&id))?;
        let has = self.entity().as_living_entity()?.mob_effect(found)?;
        Some(EffectLeft { level: has.amplifier().max(0).cast_unsigned() + 1, ticks: has.duration() })
    }
    /// Gives it an effect for `ticks` (20 a second; -1 for good) at `level`, 1 and up, when the hook returns.
    pub fn give_effect(&self, effect: impl AsRef<str>, ticks: i32, level: u32) {
        self.ask(Ask::Effect { effect: effect.as_ref().to_owned(), ticks, level });
    }
    /// Ends an effect, when the hook returns.
    pub fn end_effect(&self, effect: impl AsRef<str>) {
        self.ask(Ask::EndEffect(effect.as_ref().to_owned()));
    }
    /// Gives a player an item, with its values, when the hook returns: `ev.player().give(Item::new("gems:wand").with(&charge, 100))`. What
    /// doesn't fit drops at their feet. Nothing for anyone else.
    pub fn give(&self, item: super::values::Item) {
        self.ask(Ask::Give(item));
    }
    /// Gives a player an item, into the first bags they carry or wear that take it (`ItemBuilder::keeps`), else as `give`: a magnet, a
    /// miner's pouch.
    pub fn stow(&self, item: super::values::Item) {
        self.ask(Ask::Stow(item));
    }
    /// Opens the bag a player has in a hand, when the hook returns, as a right-click does.
    pub fn open_held(&self, hand: Hand) {
        self.more(super::asking::More::OpenHeld(hand));
    }
    /// Opens the bag a player wears in an extra slot, by the slot's name: `player.open_worn("back")` from a key.
    pub fn open_worn(&self, slot: &str) {
        self.more(super::asking::More::OpenWorn(slot.to_owned()));
    }
    /// Has it throw one of an item that's thrown (`ItemBuilder::throws`), where it looks, when the hook returns. None is taken from it.
    pub fn throw(&self, item: super::values::Item) {
        self.ask(Ask::Throw(item, None));
    }
    /// The same, at somebody, aimed a little higher the farther they are: a mob's shot.
    pub fn throw_at(&self, item: super::values::Item, at: &EntityView<'_>) {
        self.ask(Ask::Throw(item, Some(at.uuid())));
    }
    /// Wears the item in a hand by `n` uses, when the hook returns, as using it does: Unbreaking spares some, it breaks at the end, and
    /// not in Creative.
    pub fn wear_out(&self, hand: Hand, n: i32) {
        self.ask(Ask::WearOut { hand, n });
    }
    /// Has a player put one of what's in a hand on, in the first free slot of this name it goes in, when the hook returns. Nothing happens when
    /// there's none, or for anyone else.
    pub fn wear_held(&self, hand: Hand, slot: &str) {
        self.ask(Ask::WearHeld { hand, slot: slot.to_owned() });
    }
    /// Has a player wear a new item, when the hook returns: `ev.player().wear_new("ring", Item::new("gems:ruby_ring"))`. Without a free slot it
    /// goes into their inventory, or drops at their feet.
    pub fn wear_new(&self, slot: &str, item: super::values::Item) {
        self.ask(Ask::WearNew { slot: slot.to_owned(), item });
    }
    /// Takes what's in the `n`th slot of this name (from 0) off a player, when the hook returns, cursed or not: into their inventory, or at their
    /// feet.
    pub fn take_off(&self, slot: &str, n: u32) {
        self.ask(Ask::TakeOff { slot: slot.to_owned(), n, destroy: false });
    }
    /// The same, but it's gone.
    pub fn remove_worn(&self, slot: &str, n: u32) {
        self.ask(Ask::TakeOff { slot: slot.to_owned(), n, destroy: true });
    }
    /// Sits a player down on a block, when the hook returns: `ctx.player().sit(ctx.pos(), 0.5)` in a chair's `on_used`, with how high the
    /// seat is above the block's floor. On a block with `.faces_player()` they look out of its front. Sneaking gets off, beside it, and so
    /// does taking the block away. One player to a block; nothing happens for who sneaks, or is more than 16 blocks away.
    pub fn sit(&self, pos: super::hooks::Pos, height: f64) {
        self.ask(Ask::Sit(pos, height));
    }
    /// Lays a player down on one of the mods' blocks, when the hook returns, by the rules of a bed: only when it's dark, not with monsters
    /// near, not in the Nether; why not is said above their hotbar. The night passes as with beds. It doesn't change where they come back
    /// after death: `set_respawn` does.
    pub fn sleep(&self, pos: super::hooks::Pos) {
        self.ask(Ask::Sleep(pos));
    }
    /// Has it ride another entity, when the hook returns: a player on a mob, a mob on a mob. The other needs room: one place, or as many as
    /// a mod's mob has seats (`.seat(..)`). Only a mod's `.rideable(..)` mob is steered.
    pub fn ride(&self, on: &EntityView<'_>) {
        self.more(super::asking::More::Ride(on.uuid()));
    }
    /// What it rides, a boat and a mob alike; not a block's seat (`sitting_on`).
    #[must_use]
    pub fn riding(&self) -> Option<EntityView<'static>> {
        if super::seats::sitting_on(self.entity()).is_some() {
            return None;
        }
        self.entity().vehicle().map(EntityView::shared)
    }
    /// Who rides it, the one in the first seat first.
    #[must_use]
    pub fn riders(&self) -> Vec<EntityView<'static>> {
        self.entity().passengers().into_iter().map(EntityView::shared).collect()
    }
    /// Gets it up from where it sits or sleeps, or off what it rides, when the hook returns.
    pub fn stand_up(&self) {
        self.ask(Ask::StandUp);
    }
    /// Has a player come back here after death, when the hook returns, whatever is there then, and tells them so.
    pub fn set_respawn(&self, pos: super::hooks::Pos) {
        self.ask(Ask::Respawn(pos));
    }
    /// The block a player sits on, by `sit`.
    #[must_use]
    pub fn sitting_on(&self) -> Option<super::hooks::Pos> {
        super::seats::sitting_on(self.entity()).map(super::hooks::Pos::from)
    }
    /// Whether it sleeps.
    #[must_use]
    pub fn is_sleeping(&self) -> bool {
        self.entity().as_living_entity().is_some_and(crate::entity::LivingEntity::is_sleeping)
    }
    /// Heals it, when the hook returns: 2.0 is one heart. The dead stay dead.
    pub fn heal(&self, amount: f32) {
        self.ask(Ask::Heal(amount));
    }
    /// Whether it's a young one.
    #[must_use]
    pub fn is_baby(&self) -> bool {
        self.entity().as_living_entity().is_some_and(crate::entity::LivingEntity::is_baby)
    }
    /// Makes an animal a young one, which grows up in 20 minutes, or a grown one, when the hook returns. Nothing for what has no young.
    pub fn set_baby(&self, baby: bool) {
        self.ask(Ask::Young(baby));
    }
    /// Plays one of a mod's mob's own animations, by its name in the mob's file, for who sees it; again starts it over. One that
    /// loops plays until `stop_playing`. "idle", "walk" and "death" play by themselves.
    pub fn play(&self, animation: &str) {
        self.ask(Ask::Play { animation: animation.to_owned(), start: true });
    }
    /// Ends an animation `play` started.
    pub fn stop_playing(&self, animation: &str) {
        self.ask(Ask::Play { animation: animation.to_owned(), start: false });
    }
    /// Sends one of the mods' mobs somewhere, when the hook returns, at `speed` times its own; `.order()` says how it goes. A new one
    /// takes the old one's place. It needs `.orders()` in its goals, and goes at most half a minute.
    pub fn walk_to(&self, pos: super::hooks::Pos, speed: f64) {
        self.ask(Ask::WalkTo { to: pos, speed });
    }
    /// Sends it to a place in a dimension, a mod's (`Registrar::dimension`) or `"minecraft:the_nether"`, when the hook returns and the land
    /// there is made: a player sees "loading" for a moment, any other entity goes with what it carries. It stands on the block's floor, in
    /// whatever is there. Not between domains.
    pub fn send(&self, dimension: impl AsRef<str>, pos: super::hooks::Pos) {
        self.ask(Ask::Send { dimension: dimension.as_ref().to_owned(), to: super::dimensions::To::Pos(pos.into()) });
    }
    /// The same to the highest free ground at `x`, `z`, or up to 16 blocks beside it; where there's none, on a small platform of stone.
    pub fn send_to_ground(&self, dimension: impl AsRef<str>, x: i32, z: i32) {
        self.ask(Ask::Send { dimension: dimension.as_ref().to_owned(), to: super::dimensions::To::Ground(x, z) });
    }
    /// How its last `walk_to` goes; `None` without one, or after `stop`.
    #[must_use]
    pub fn order(&self) -> Option<Order> {
        super::mob_code::order(self.entity())
    }
    /// Has one of the mods' mobs look at an entity, by its id, for two seconds, while it walks too: `ctx.me().look_at(&ctx.player().uuid())`.
    pub fn look_at(&self, id: &str) {
        self.ask(Ask::LookAt(id.to_owned()));
    }
    /// Has it look at a block for two seconds.
    pub fn look_at_pos(&self, pos: super::hooks::Pos) {
        self.ask(Ask::LookAtPos(pos));
    }
    /// Sends one of the mods' mobs against an entity, by its id, before whom it goes for by itself: until that one is dead or farther than
    /// its `.follow_range`, or `stop`. It needs `melee` in its goals. Not against a player in Creative.
    pub fn attack(&self, id: &str) {
        self.ask(Ask::Attack(id.to_owned()));
    }
    /// Ends what `walk_to`, `look_at` and `attack` said. What it does by itself goes on.
    pub fn stop(&self) {
        self.ask(Ask::Stop);
    }
    /// Whom a mob fights now, by itself or as `attack` said.
    #[must_use]
    pub fn target(&self) -> Option<EntityView<'static>> {
        super::mob_code::target(self.entity()).map(EntityView::shared)
    }
    /// Hurts it, when the hook returns, with armor and other mods' say as any damage: `hurt("minecraft:magic", 4.0)`.
    pub fn hurt(&self, damage_type: &str, amount: f32) {
        self.ask(Ask::Hurt { kind: damage_type.to_owned(), amount, by: None });
    }
    /// Hurts it in the name of another entity, by its id: `hurt_by(&ctx.player_id(), "minecraft:player_attack", 4.0)`.
    pub fn hurt_by(&self, by: &str, damage_type: &str, amount: f32) {
        self.ask(Ask::Hurt { kind: damage_type.to_owned(), amount, by: Some(by.to_owned()) });
    }
    /// Changes an attribute, when the hook returns, under a name of the mod's own: the same name again replaces it.
    /// `change("minecraft:max_health", "hearts", Change::Add, 4.0)` is two more hearts. It stays, over restarts and
    /// death, until `unchange`, or until the mod goes.
    pub fn change(&self, attribute: impl AsRef<str>, name: &str, how: Change, amount: f64) {
        self.ask(Ask::Attribute { attribute: attribute.as_ref().to_owned(), name: name.to_owned(), to: Some((how, amount)), lasting: true });
    }
    /// The same, but only until the entity is loaded again (a player: until they leave or die).
    pub fn change_until_reload(&self, attribute: impl AsRef<str>, name: &str, how: Change, amount: f64) {
        self.ask(Ask::Attribute { attribute: attribute.as_ref().to_owned(), name: name.to_owned(), to: Some((how, amount)), lasting: false });
    }
    /// Takes the mod's own change of this name off, when the hook returns.
    pub fn unchange(&self, attribute: impl AsRef<str>, name: &str) {
        self.ask(Ask::Attribute { attribute: attribute.as_ref().to_owned(), name: name.to_owned(), to: None, lasting: true });
    }
}

/// For other tests: a mod's lasting change, at once.
#[cfg(test)]
pub(super) fn ask_now(entity: &dyn crate::entity::LivingEntity, attribute: &str, name: &str, amount: f64) {
    let attribute = REGISTRY.attributes.by_key(&attribute.parse().unwrap()).unwrap();
    super::attributes::change(entity, "example_gems", attribute, name, Some((Change::Add, amount)), true);
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use glam::DVec3;
    use steel_registry::{vanilla_attributes, vanilla_damage_types, vanilla_entities};
    use steel_utils::ChunkPos;

    use super::*;
    use crate::entity::entities::PigEntity;
    use crate::entity::{Entity as _, LivingEntity as _, next_entity_id};
    use crate::mods::weld_api::events::{Events, set_test_events};
    use crate::mods::weld_api::hooks::{Hook, ModRef};
    use crate::test_support::{TestWorld, fresh_test_world, insert_ready_full_chunk};

    fn pig(name: &'static str) -> (TestWorld, Arc<PigEntity>) {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world(name);
        let pos = DVec3::new(0.5, 64.0, 0.5);
        insert_ready_full_chunk(&fixture.world, ChunkPos::from_entity_pos(pos));
        let pig = Arc::new(PigEntity::new(&vanilla_entities::PIG, next_entity_id(), pos, Arc::downgrade(&fixture.world)));
        fixture.world.try_add_entity(Arc::<PigEntity>::clone(&pig)).expect("the pig joins the loaded chunk");
        (fixture, pig)
    }

    /// A hook's changes to `pig`, applied after it.
    fn hook(pig: &PigEntity, f: impl FnOnce(&EntityView<'_>)) {
        writes::open(100);
        f(&EntityView::of(pig));
        writes::close().expect("few changes").apply(ModRef::of("example_gems"));
    }

    #[test]
    fn a_mod_reads_and_changes_an_entity() {
        let (fixture, pig) = pig("entities_change");
        hook(&pig, |e| {
            e.give_effect("minecraft:speed", 100, 2);
            e.hurt("minecraft:magic", 4.0);
            e.change("minecraft:max_health", "big", Change::MultiplyBase, 1.0);
            assert_eq!((e.effect("minecraft:speed"), e.health()), (None, Some(10.0)), "after the hook, not at once");
        });
        let found = EntityView::shared(find_in(&fixture.world, &pig.uuid()).expect("found by id"));
        assert_eq!(found.effect("minecraft:speed"), Some(EffectLeft { level: 2, ticks: 100 }));
        assert_eq!((found.health(), found.attribute("minecraft:max_health")), (Some(6.0), Some(20.0)));
        assert!(pig.attributes().lock().has_modifier(vanilla_attributes::MAX_HEALTH, &"weld:example_gems/big".parse().unwrap()));
        assert_eq!((found.attribute("minecraft:nothing"), found.effect("nonsense!")), (None, None));
        hook(&pig, |e| {
            e.heal(100.0);
            e.end_effect("minecraft:speed");
        });
        assert_eq!((found.health(), found.effect("minecraft:speed")), (Some(20.0), None));
        hook(&pig, |e| e.unchange("minecraft:max_health", "big"));
        assert_eq!(found.health(), Some(10.0), "no more than the maximum");
        // Wrong names and numbers do nothing; an entity that's gone is left out.
        hook(&pig, |e| {
            e.hurt("minecraft:magick", 4.0);
            e.hurt("minecraft:magic", f32::NAN);
            e.heal(-3.0);
            e.give_effect("minecraft:sped", 1, 1);
        });
        assert_eq!(found.health(), Some(10.0));
        let id = pig.uuid();
        hook(&pig, |e| {
            e.hurt("minecraft:magic", 4.0);
            pig.set_removed(crate::entity::RemovalReason::Discarded);
        });
        assert!(find_in(&fixture.world, &id).is_none());
    }

    #[test]
    fn mistakes_say_what_is_wrong() {
        crate::bootstrap::init_globals();
        let why = |a: Ask| a.look_up().err().unwrap();
        assert_eq!(why(Ask::EndEffect("minecraft:sped".into())), "\"minecraft:sped\" is not an effect; did you mean \"minecraft:speed\"?");
        assert!(why(Ask::Hurt { kind: "minecraft:magic".into(), amount: 1.0, by: Some("me".into()) }).contains("isn't an entity's id"));
        let to = Some((Change::Add, f64::INFINITY));
        assert!(why(Ask::Attribute { attribute: "minecraft:luck".into(), name: "a".into(), to, lasting: true }).contains("isn't by a number"));
    }

    /// Bug G7: damage answered with more damage, forever, stops.
    #[test]
    fn damage_answered_with_damage_stops() {
        let (fixture, pig) = pig("entities_g7");
        let hits = Arc::new(Mutex::new(0));
        let mut events = Events::default();
        for name in ["example_gems", "damage_test"] {
            let hits = Arc::clone(&hits);
            events.entity_damaged.push((
                ModRef::of(name),
                Hook::Native(Arc::new(move |ev| {
                    *hits.lock().unwrap() += 1;
                    ev.entity().heal(1000.0);
                    ev.entity().hurt("minecraft:magic", ev.amount() + 0.01); // more than the last, so it lands
                })),
            ));
        }
        let _events = set_test_events(events);
        pig.hurt_server(&fixture.world, &DamageSource::environment(&vanilla_damage_types::MAGIC), 0.01);
        let hits = *hits.lock().unwrap();
        assert!((2..=2 * (writes::MAX_NESTING + 1)).contains(&hits), "{hits} hits");
    }
}
