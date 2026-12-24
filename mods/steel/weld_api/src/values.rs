//! Values on items and creatures (design, step9k.md §1 and §2): `let mined = reg.item_data::<u32>("mined")`, then
//! `mined.update(&ev.tool(), ..)`; `reg.entity_data(..)`'s handle is in `saved`.
//!
//! - Kept in the item's `minecraft:custom_data`, under [`ROOT`] and the full key, as JSON text: the item carries them wherever the
//!   game takes it, and stacks with others don't stack. A creature's are in its own custom data, under [`ENTITY`].
//! - **A hand's**, and those of what's worn in an extra slot, are changes to the entity that has it, queued as all others (`entities::Do::Value`): made when the hook
//!   returns, if the same item is still there. A `get` in the same call sees them.
//! - **A slot's** of a block or a screen are changed at once, through the slot's own calls (`Kept::set_value`).
//! - [`Item`]: one to give, drop or put in a slot, with its values.

use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use serde::Serialize;
use serde::de::DeserializeOwned;
use simdnbt::owned::{NbtCompound, NbtTag};
use steel_registry::data_components::vanilla_components::{CUSTOM_DATA, CustomData, DAMAGE};
use steel_registry::item_stack::ItemStack;
use steel_utils::types::InteractionHand;
use uuid::Uuid;

use crate::entity::Entity;
use crate::world::World;

use super::entities::Do;
use super::hooks::Held;
use super::saved::{Scope, changed, declared, decode, encode, handle, warn_once};
use super::writes::{self, Change};

/// Where an item's custom data has them.
pub(crate) const ROOT: &str = "weld_item";
/// Where an entity's has them: another name, as an item that becomes an entity hands over its custom data.
pub(crate) const ENTITY: &str = "weld_entity";
/// The most a value takes, and all of one item's or entity's together (bug K11).
const MAX_VALUE: usize = 2 * 1024;
const MAX_ALL: usize = 8 * 1024;

/// Where on an entity an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Hand(InteractionHand),
    /// A player's extra slot (`worn`).
    Worn(usize),
}

/// Where an item was seen.
#[derive(Clone)]
pub(crate) struct At {
    id: Uuid,
    place: Place,
    world: Arc<World>,
}

impl At {
    pub(crate) fn new(entity: &dyn Entity, place: Place) -> Option<Self> {
        Some(Self { id: entity.uuid(), place, world: entity.level()? })
    }
    pub(crate) const fn whose(&self) -> (Uuid, Place) {
        (self.id, self.place)
    }
}

impl fmt::Debug for At {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} of {}", self.place, self.id)
    }
}

// ---- On a stack ----

/// A value in custom data.
fn value_in(custom: &NbtCompound, root: &str, key: &str) -> Option<Vec<u8>> {
    Some(custom.compound(root)?.string(key)?.to_string().into_bytes())
}

/// Sets or removes one, leaving nothing empty behind; why it can't as an error.
fn put_in(custom: &mut NbtCompound, root: &str, key: &str, value: Option<&[u8]>) -> Result<(), String> {
    let mut ours = custom.compound(root).cloned().unwrap_or_default();
    ours.remove(key);
    if let Some(value) = value {
        let text = std::str::from_utf8(value).map_err(|_| "it isn't text".to_owned())?;
        let all: usize = ours.iter().map(|(k, v)| k.len() + v.string().map_or(0, |s| s.len())).sum();
        if value.len() > MAX_VALUE || all + key.len() + value.len() > MAX_ALL {
            return Err(format!("it's {} bytes, beside {all} that are there: a value takes at most {MAX_VALUE}, all together {MAX_ALL}", value.len()));
        }
        ours.insert(key, NbtTag::String(text.into()));
    }
    custom.remove(root);
    if !ours.is_empty() {
        custom.insert(root, NbtTag::Compound(ours));
    }
    Ok(())
}

/// The item's value for a full key.
pub(crate) fn of(stack: &ItemStack, key: &str) -> Option<Vec<u8>> {
    value_in(stack.get(CUSTOM_DATA)?.as_compound(), ROOT, key)
}

/// An entity's.
pub(crate) fn of_entity(entity: &dyn Entity, key: &str) -> Option<Vec<u8>> {
    value_in(&entity.custom_data(), ENTITY, key)
}

/// Sets or removes an entity's.
pub(crate) fn put_entity(entity: &dyn Entity, key: &str, value: Option<&[u8]>) {
    if of_entity(entity, key).as_deref() == value {
        return;
    }
    let mut custom = entity.custom_data();
    match put_in(&mut custom, ENTITY, key, value) {
        Ok(()) => entity.set_custom_data(custom),
        Err(why) => warn_once(&format!("{key}@too big"), || format!("entity data `{key}` isn't set: {why}")),
    }
}

/// Sets (`Some`) or removes (`None`) it: whether that changed anything, or why it can't.
pub(crate) fn put(stack: &mut ItemStack, key: &str, value: Option<&[u8]>) -> Result<bool, String> {
    if stack.is_empty() || of(stack, key).as_deref() == value {
        return Ok(false);
    }
    let mut custom = stack.get(CUSTOM_DATA).map(CustomData::copy_tag).unwrap_or_default();
    put_in(&mut custom, ROOT, key, value)?;
    set_custom(stack, custom);
    Ok(true)
}

/// None at all rather than an empty one, so the item stacks with those that never had any.
pub(crate) fn set_custom(stack: &mut ItemStack, custom: NbtCompound) {
    match CustomData::try_from_compound(custom).filter(|c| !c.is_empty()) {
        Some(custom) => stack.set(CUSTOM_DATA, custom),
        None => stack.remove(CUSTOM_DATA),
    }
}

/// Whether it's the same item as before, whatever its values, its wear, what it holds (a bag) and how many there are (bug K9).
pub(crate) fn same(a: &ItemStack, b: &ItemStack) -> bool {
    let bare = |s: &ItemStack| {
        let mut s = s.clone();
        s.clear(DAMAGE);
        if let Some(mut custom) = s.get(CUSTOM_DATA).map(CustomData::copy_tag) {
            custom.remove(ROOT);
            custom.remove(super::kept::HELD_KEY);
            set_custom(&mut s, custom);
        }
        super::kept::bag::without_contents(&mut s);
        s
    };
    ItemStack::is_same_item(a, b) && ItemStack::is_same_item_same_components(&bare(a), &bare(b))
}

// ---- In a hand ----

/// The value of what a hook sees: the call's own change, else the item's.
fn read(held: &Held, key: &str) -> Option<Vec<u8>> {
    held.at.as_ref().and_then(|at| writes::pending_value(&at.id, at.place, key)).unwrap_or_else(|| of(&held.stack, key))
}

fn write(held: &Held, key: &'static str, value: Option<Vec<u8>>) {
    if held.is_empty() || read(held, key) == value {
        return;
    }
    let Some(at) = held.at.as_ref().filter(|_| writes::is_open()) else {
        warn_once(&format!("{key}@a copy"), || {
            format!(
                "item data `{key}`: a hook set it on an item that it only gets to look at, so nothing changes. A hand's item can be changed where the \
                 hook may change the world; a slot's with `set_value(slot, ..)`"
            )
        });
        return;
    };
    // Said here, where it's this mod's.
    if let Err(why) = put(&mut held.stack.clone(), key, value.as_deref()) {
        warn_once(&format!("{key}@too big"), || format!("item data `{key}` isn't set: {why}"));
        return;
    }
    let what = Do::Value { place: at.place, seen: held.stack.clone(), key, value };
    writes::queue(&at.world, Change::Entity { id: at.id, what: Box::new(what) });
}

/// Does a queued one, to the item that's there now.
pub(crate) fn apply(stack: &mut ItemStack, seen: &ItemStack, key: &str, value: Option<&[u8]>) {
    if !stack.is_empty()
        && same(stack, seen)
        && let Err(why) = put(stack, key, value)
    {
        warn_once(&format!("{key}@too big"), || format!("item data `{key}` isn't set: {why}"));
    }
}

// ---- What mods use ----

handle!(ItemData, "A value kept on an item (`Registrar::item_data`): it goes where the item goes.");

impl<T: Serialize + DeserializeOwned> ItemData<T> {
    /// The item's value; `None` when unset.
    #[must_use]
    pub fn get(&self, item: &Held) -> Option<T> {
        decode(self.key, &read(item, self.key)?)
    }
    /// Sets the value of an item in a hand (all of the stack), when the hook returns. For a slot's: `set_value` of the block or screen.
    pub fn set(&self, item: &Held, value: T) {
        if let Some(bytes) = encode(self.key, &value) {
            write(item, self.key, Some(bytes));
        }
    }
    /// Removes it.
    pub fn remove(&self, item: &Held) {
        write(item, self.key, None);
    }
    /// Reads, changes and keeps the item's value (`None` when unset; leave it `None` to remove it).
    pub fn update<R>(&self, item: &Held, f: impl FnOnce(&mut Option<T>) -> R) -> R {
        let (out, change) = changed(self.key, read(item, self.key), f);
        if let Some(value) = change {
            write(item, self.key, value);
        }
        out
    }
    /// The full key and the value's bytes.
    pub(crate) fn bytes(&self, value: &T) -> Option<(&'static str, Vec<u8>)> {
        Some((self.key, encode(self.key, value)?))
    }
    pub(crate) const fn key(&self) -> &'static str {
        self.key
    }
}

/// An item to give, drop or put somewhere: `Item::new("gems:wand").count(2).with(&charge, 100)`. The name may have components, as
/// `/give` takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "give it, drop it or put it in a slot"]
pub struct Item {
    pub(crate) name: String,
    pub(crate) count: i32,
    pub(crate) values: Vec<(String, Vec<u8>)>,
}

impl Item {
    /// One of `name`, `"minecraft:stick"` or a mod's own (`Registrar::item`'s).
    pub fn new(name: impl AsRef<str>) -> Self {
        Self { name: name.as_ref().to_owned(), count: 1, values: Vec::new() }
    }
    /// How many.
    pub fn count(mut self, count: i32) -> Self {
        self.count = count;
        self
    }
    /// With a value.
    pub fn with<T: Serialize + DeserializeOwned>(mut self, data: &ItemData<T>, value: T) -> Self {
        self.values.extend(data.bytes(&value).map(|(key, bytes)| (key.to_owned(), bytes)));
        self
    }
    /// The stack; what's wrong with it as an error.
    pub(crate) fn stack(&self) -> Result<ItemStack, String> {
        let mut stack = super::hooks::item_from(&self.name).map_err(|why| format!("\"{}\" {why}", self.name))?;
        if self.count <= 0 {
            return Ok(ItemStack::empty());
        }
        stack.set_count(self.count);
        for (key, value) in &self.values {
            put(&mut stack, key, Some(value)).map_err(|why| format!("\"{}\" can't have `{key}`: {why}", self.name))?;
        }
        Ok(stack)
    }
}

// ---- WebAssembly: by short key and bytes ----

pub(crate) fn wasm_get(owner: &str, held: &Held, key: &str) -> Option<Vec<u8>> {
    read(held, &declared(owner, key, Scope::Item)?)
}

pub(crate) fn wasm_set(owner: &str, held: &Held, key: &str, value: Option<Vec<u8>>) {
    if let Some(full) = declared(owner, key, Scope::Item) {
        write(held, super::saved::intern(full), value);
    }
}

/// The full key of a package's declared one.
pub(crate) fn full_key(owner: &str, key: &str) -> Option<String> {
    declared(owner, key, Scope::Item)
}

/// A package's item: its values' keys made whole, undeclared ones left out.
pub(crate) fn wasm_item(owner: &str, name: String, count: i32, values: Vec<(String, Vec<u8>)>) -> Item {
    let values = values.into_iter().filter_map(|(key, value)| Some((declared(owner, &key, Scope::Item)?, value))).collect();
    Item { name, count, values }
}

#[cfg(test)]
mod tests;
