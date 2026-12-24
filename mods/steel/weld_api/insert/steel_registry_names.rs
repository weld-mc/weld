//! Weld's second module in steel-registry: where a saved item names something from a registry a mod can add to
//! (step9g.md, "Names on items"). One table for its three users: the load path (an unknown name keeps the chunk on
//! disk), the removal's scan (counts removed names) and its conversion (takes them out).
//!
//! [`component`] walks one component's saved value and asks `gone` about every name in it. Where `gone` says yes the
//! name is taken out: an entry of a list goes, a field with a default goes back to it, and a component that can't do
//! without the name goes whole, back to the item's own. A `gone` that always says no changes nothing.

use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
use steel_utils::Identifier;

use crate::{REGISTRY, Registry, RegistryExt as _};

macro_rules! registries {
    ($($name:ident $word:literal $field:ident $by_key:ident;)*) => {
        /// A registry mods can add to, other than blocks and items.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Of { $($name),* }

        impl Of {
            pub const ALL: &'static [Of] = &[$(Of::$name),*];

            /// What one entry is called, in messages and in the content list.
            #[must_use]
            pub const fn word(self) -> &'static str {
                match self { $(Of::$name => $word),* }
            }

            /// Whether this server has it (an old name counts).
            #[must_use]
            pub fn known(self, key: &Identifier) -> bool {
                match self { $(Of::$name => REGISTRY.$field.by_key(key).is_some()),* }
            }

            /// Whether `registry`, still being filled, has it.
            #[must_use]
            pub fn registered(self, registry: &Registry, key: &Identifier) -> bool {
                match self { $(Of::$name => registry.$field.by_key(key).is_some()),* }
            }

            /// Makes `old` a second name for `new`, before the freeze: every reader finds the entry under both, and
            /// saves use the new one. `false`: there is no `new`, or `old` is still an entry.
            pub fn second_name(self, registry: &mut Registry, old: &Identifier, new: &Identifier) -> bool {
                match self { $(Of::$name => {
                    let names = &mut registry.$field.$by_key;
                    let Some(id) = names.get(new).copied() else { return false };
                    if names.contains_key(old) {
                        return false;
                    }
                    names.insert(old.clone(), id);
                    true
                }),* }
            }
        }
    };
}

registries! {
    Attribute "attribute" attributes attributes_by_key;
    BannerPattern "banner pattern" banner_patterns banner_patterns_by_key;
    Biome "biome" biomes biomes_by_key;
    DamageType "damage type" damage_types damage_types_by_key;
    Effect "effect" mob_effects effects_by_key;
    Enchantment "enchantment" enchantments enchantments_by_key;
    EntityType "mob" entity_types types_by_key;
    Potion "potion" potions potions_by_key;
    Song "song" jukebox_songs jukebox_songs_by_key;
    Sound "sound" sound_events sound_events_by_key;
    TrimMaterial "trim material" trim_materials trim_materials_by_key;
    TrimPattern "trim pattern" trim_patterns trim_patterns_by_key;
}

/// The same second name for an item (`Of` has none of those): `false` when there's no `new`, or `old` is still an item.
pub fn item_second_name(registry: &mut Registry, old: &Identifier, new: &Identifier) -> bool {
    let names = &mut registry.items.items_by_key;
    let Some(id) = names.get(new).copied() else { return false };
    if names.contains_key(old) {
        return false;
    }
    names.insert(old.clone(), id);
    true
}

impl Of {
    #[must_use]
    pub fn by_word(word: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|of| of.word() == word)
    }
}

/// Asked about every name; `true` takes it out.
pub type Gone<'g> = dyn FnMut(Of, &str) -> bool + 'g;

/// What a walk did to a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Done {
    Same,
    Changed,
    /// Nothing is left of it: whoever holds it drops it.
    Drop,
}

/// The components that can name something: every other one is skipped without a look inside.
pub const COMPONENTS: &[&str] = &[
    "minecraft:attribute_modifiers",
    "minecraft:banner_patterns",
    "minecraft:bees",
    "minecraft:blocks_attacks",
    "minecraft:break_sound",
    "minecraft:can_break",
    "minecraft:can_place_on",
    "minecraft:consumable",
    "minecraft:damage_resistant",
    "minecraft:damage_type",
    "minecraft:death_protection",
    "minecraft:enchantments",
    "minecraft:entity_data",
    "minecraft:equippable",
    "minecraft:instrument",
    "minecraft:jukebox_playable",
    "minecraft:kinetic_weapon",
    "minecraft:piercing_weapon",
    "minecraft:potion_contents",
    "minecraft:provides_banner_patterns",
    "minecraft:provides_trim_material",
    "minecraft:stored_enchantments",
    "minecraft:suspicious_stew_effects",
    "minecraft:trim",
];

/// Not components, but walked like them: what a spawner saves as `SpawnData` and `SpawnPotentials`.
pub const SPAWN_DATA: &str = "weld:spawn_data";
pub const SPAWN_POTENTIALS: &str = "weld:spawn_potentials";

/// Every component of a saved item's `components`. Returns whether anything changed.
pub fn components(all: &mut NbtCompound, gone: &mut Gone<'_>) -> bool {
    let mut changed = false;
    for key in COMPONENTS {
        let Some(value) = all.get_mut(key) else { continue };
        match component(key, value, gone) {
            Done::Same => {}
            Done::Changed => changed = true,
            Done::Drop => {
                all.remove(key);
                changed = true;
            }
        }
    }
    changed
}

/// One component's saved value (`minecraft:trim` and the like).
pub fn component(key: &str, value: &mut NbtTag, gone: &mut Gone<'_>) -> Done {
    match key {
        "minecraft:enchantments" | "minecraft:stored_enchantments" => match value {
            NbtTag::Compound(levels) => {
                let names: Vec<String> = levels.iter().map(|(k, _)| k.to_str().into_owned()).collect();
                let mut done = Done::Same;
                for name in names {
                    if gone(Of::Enchantment, &name) {
                        levels.remove(&name);
                        done = Done::Changed;
                    }
                }
                if done == Done::Changed && levels.is_empty() { Done::Drop } else { done }
            }
            _ => Done::Same,
        },
        // Even an empty list stays: it says the item has none, where the item's own might have some.
        "minecraft:attribute_modifiers" => match entries(value, &mut |c, gone| field(c, "type", Of::Attribute, gone), gone) {
            Done::Drop => Done::Changed,
            done => done,
        },
        "minecraft:banner_patterns" => entries(value, &mut |c, gone| field(c, "pattern", Of::BannerPattern, gone), gone),
        "minecraft:suspicious_stew_effects" => effects(value, gone),
        // The mob in a spawn egg (also a vanilla egg somebody gave another mob), in a hive, and in a spawner.
        "minecraft:entity_data" => match value {
            NbtTag::Compound(c) => entity(c, gone),
            _ => Done::Same,
        },
        "minecraft:bees" => entries(value, &mut |c, gone| entity_at(c, "entity_data", gone), gone),
        SPAWN_DATA => match value {
            NbtTag::Compound(c) => entity_at(c, "entity", gone),
            _ => Done::Same,
        },
        SPAWN_POTENTIALS => entries(
            value,
            &mut |c, gone| match c.get_mut("data") {
                Some(NbtTag::Compound(data)) => entity_at(data, "entity", gone),
                _ => Done::Same,
            },
            gone,
        ),
        "minecraft:potion_contents" => match value {
            NbtTag::String(_) => holder(value, Of::Potion, gone),
            NbtTag::Compound(c) => {
                let mut changed = optional(c, "potion", &mut |v, gone| holder(v, Of::Potion, gone), gone);
                changed |= optional(c, "custom_effects", &mut effects, gone);
                match (changed, c.is_empty()) {
                    (false, _) => Done::Same,
                    (true, false) => Done::Changed,
                    (true, true) => Done::Drop,
                }
            }
            _ => Done::Same,
        },
        "minecraft:consumable" => fields(value, &["sound"], "on_consume_effects", gone),
        "minecraft:death_protection" => fields(value, &[], "death_effects", gone),
        "minecraft:damage_resistant" => match value {
            NbtTag::Compound(c) => match c.get_mut("types") {
                Some(types) => holder(types, Of::DamageType, gone),
                None => Done::Same,
            },
            _ => Done::Same,
        },
        "minecraft:blocks_attacks" => {
            let NbtTag::Compound(c) = value else { return Done::Same };
            let mut changed = sounds(c, &["block_sound", "disabled_sound"], gone);
            changed |= optional(c, "bypassed_by", &mut |v, gone| holder(v, Of::DamageType, gone), gone);
            // A rule left with no damage type goes: without `type` it would block every kind. An empty list stays,
            // since leaving it out means "blocks everything".
            if let Some(rules) = c.get_mut("damage_reductions") {
                changed |= entries(rules, &mut |r, gone| field(r, "type", Of::DamageType, gone), gone) != Done::Same;
            }
            if changed { Done::Changed } else { Done::Same }
        }
        "minecraft:provides_banner_patterns" => holder(value, Of::BannerPattern, gone),
        "minecraft:provides_trim_material" => holder(value, Of::TrimMaterial, gone),
        "minecraft:damage_type" => holder(value, Of::DamageType, gone),
        "minecraft:jukebox_playable" => holder(value, Of::Song, gone),
        "minecraft:break_sound" => holder(value, Of::Sound, gone),
        "minecraft:trim" => match value {
            NbtTag::Compound(c) => {
                let material = field(c, "material", Of::TrimMaterial, gone);
                let pattern = field(c, "pattern", Of::TrimPattern, gone);
                if material == Done::Drop || pattern == Done::Drop { Done::Drop } else { Done::Same }
            }
            _ => Done::Same,
        },
        // A spelled-out instrument needs its sound.
        "minecraft:instrument" => match value {
            NbtTag::Compound(c) => field(c, "sound_event", Of::Sound, gone),
            _ => Done::Same,
        },
        "minecraft:equippable" => sound_fields(value, &["equip_sound", "shearing_sound"], gone),
        "minecraft:kinetic_weapon" | "minecraft:piercing_weapon" => sound_fields(value, &["sound", "hit_sound"], gone),
        // A condition that names something gone can never hold again: that condition goes.
        "minecraft:can_break" | "minecraft:can_place_on" => match value {
            NbtTag::Compound(c) => {
                if condition(c, gone) { Done::Drop } else { Done::Same }
            }
            _ => entries(value, &mut |c, gone| if condition(c, gone) { Done::Drop } else { Done::Same }, gone),
        },
        _ => Done::Same,
    }
}

/// A name, a list of names, or something spelled out (left alone, as is a `#tag`).
fn holder(value: &mut NbtTag, of: Of, gone: &mut Gone<'_>) -> Done {
    let mut is_gone = |s: &str| !s.starts_with('#') && gone(of, s);
    match value {
        NbtTag::String(s) => {
            if is_gone(&s.to_str()) { Done::Drop } else { Done::Same }
        }
        NbtTag::List(NbtList::String(names)) => {
            let before = names.len();
            names.retain(|s| !is_gone(&s.to_str()));
            if names.len() == before {
                Done::Same
            } else if names.is_empty() {
                Done::Drop
            } else {
                Done::Changed
            }
        }
        _ => Done::Same,
    }
}

/// A field its compound can't do without.
fn field(c: &mut NbtCompound, key: &str, of: Of, gone: &mut Gone<'_>) -> Done {
    c.get_mut(key).map_or(Done::Same, |v| holder(v, of, gone))
}

/// A field with a default: when nothing is left of it, it's taken out. Returns whether anything changed.
fn optional(c: &mut NbtCompound, key: &str, walk: &mut dyn FnMut(&mut NbtTag, &mut Gone<'_>) -> Done, gone: &mut Gone<'_>) -> bool {
    let Some(value) = c.get_mut(key) else { return false };
    let done = walk(value, gone);
    if done == Done::Drop {
        c.remove(key);
    }
    done != Done::Same
}

fn sounds(c: &mut NbtCompound, keys: &[&str], gone: &mut Gone<'_>) -> bool {
    let mut changed = false;
    for key in keys {
        changed |= optional(c, key, &mut |v, gone| holder(v, Of::Sound, gone), gone);
    }
    changed
}

fn sound_fields(value: &mut NbtTag, keys: &[&str], gone: &mut Gone<'_>) -> Done {
    let NbtTag::Compound(c) = value else { return Done::Same };
    if sounds(c, keys, gone) { Done::Changed } else { Done::Same }
}

/// A list of compounds: `walk` says which go.
fn entries(value: &mut NbtTag, walk: &mut dyn FnMut(&mut NbtCompound, &mut Gone<'_>) -> Done, gone: &mut Gone<'_>) -> Done {
    let NbtTag::List(NbtList::Compound(list)) = value else { return Done::Same };
    let mut done = Done::Same;
    list.retain_mut(|c| {
        let this = walk(c, gone);
        if this != Done::Same {
            done = Done::Changed;
        }
        this != Done::Drop
    });
    if done == Done::Changed && list.is_empty() { Done::Drop } else { done }
}

/// An entity saved inside something: it goes with its kind, and so does a removed one riding it.
fn entity(c: &mut NbtCompound, gone: &mut Gone<'_>) -> Done {
    if field(c, "id", Of::EntityType, gone) == Done::Drop {
        return Done::Drop;
    }
    let riders = optional(c, "Passengers", &mut |v, gone| entries(v, &mut entity, gone), gone);
    if riders { Done::Changed } else { Done::Same }
}

fn entity_at(c: &mut NbtCompound, key: &str, gone: &mut Gone<'_>) -> Done {
    match c.get_mut(key) {
        Some(NbtTag::Compound(e)) => entity(e, gone),
        _ => Done::Same,
    }
}

/// Status effects with their length and strength; one may hide a longer, weaker one inside.
fn effects(value: &mut NbtTag, gone: &mut Gone<'_>) -> Done {
    fn effect(c: &mut NbtCompound, gone: &mut Gone<'_>) -> Done {
        if field(c, "id", Of::Effect, gone) == Done::Drop {
            return Done::Drop;
        }
        let hidden = optional(
            c,
            "hidden_effect",
            &mut |v, gone| match v {
                NbtTag::Compound(inner) => effect(inner, gone),
                _ => Done::Same,
            },
            gone,
        );
        if hidden { Done::Changed } else { Done::Same }
    }
    entries(value, &mut effect, gone)
}

/// `consumable` and `death_protection`: sounds, and the list of what happens.
fn fields(value: &mut NbtTag, sound_keys: &[&str], list: &str, gone: &mut Gone<'_>) -> Done {
    let NbtTag::Compound(c) = value else { return Done::Same };
    let mut changed = sounds(c, sound_keys, gone);
    changed |= optional(
        c,
        list,
        &mut |v, gone| {
            entries(
                v,
                &mut |e, gone| {
                    if field(e, "sound", Of::Sound, gone) == Done::Drop {
                        return Done::Drop;
                    }
                    // `apply_effects` has effects with their length, `remove_effects` names.
                    match e.get_mut("effects") {
                        Some(v @ NbtTag::List(NbtList::Compound(_))) => effects(v, gone),
                        Some(v) => holder(v, Of::Effect, gone),
                        None => Done::Same,
                    }
                },
                gone,
            )
        },
        gone,
    );
    if changed { Done::Changed } else { Done::Same }
}

/// Whether a block condition (`can_break`) asks for something gone: exact components, or conditions on them.
fn condition(c: &mut NbtCompound, gone: &mut Gone<'_>) -> bool {
    let mut hit = false;
    if let Some(NbtTag::Compound(exact)) = c.get_mut("components") {
        hit |= components(exact, gone);
    }
    if let Some(partial) = c.get("predicates") {
        hit |= names_gone(partial, None, gone);
    }
    hit
}

/// In a condition on components every name sits under a key that says what it is.
fn names_gone(tag: &NbtTag, of: Option<Of>, gone: &mut Gone<'_>) -> bool {
    let mut name = |s: &str| of.is_some_and(|of| !s.starts_with('#') && gone(of, s));
    match tag {
        NbtTag::String(s) => name(&s.to_str()),
        NbtTag::List(NbtList::String(names)) => names.iter().fold(false, |hit, s| hit | name(&s.to_str())),
        NbtTag::List(NbtList::Compound(list)) => list.iter().fold(false, |hit, c| hit | names_gone_in(c, gone)),
        NbtTag::Compound(c) => names_gone_in(c, gone),
        _ => false,
    }
}

fn names_gone_in(c: &NbtCompound, gone: &mut Gone<'_>) -> bool {
    let mut hit = false;
    for (key, value) in c.iter() {
        let key = key.to_str();
        if key == "components"
            && let NbtTag::Compound(exact) = value
        {
            hit |= components(&mut exact.clone(), gone);
            continue;
        }
        let of = match key.strip_prefix("minecraft:").unwrap_or(&key) {
            "attribute" => Some(Of::Attribute),
            "enchantments" => Some(Of::Enchantment),
            "material" => Some(Of::TrimMaterial),
            "pattern" => Some(Of::TrimPattern),
            "potion_contents" => Some(Of::Potion),
            "song" => Some(Of::Song),
            _ => None,
        };
        hit |= names_gone(value, of, gone);
    }
    hit
}

/// Hook (`tail` on `ItemEnchantments::from_nbt_tag`): it keeps the saved names themselves, so an old one gets the
/// new name here. With both on one item the higher level stays.
pub fn enchantments_read(read: &mut Option<crate::data_components::vanilla_components::ItemEnchantments>) {
    let Some(item) = read else { return };
    let new_name = |saved: &Identifier| REGISTRY.enchantments.by_key(saved).filter(|e| e.key != *saved).map(|e| e.key.clone());
    let old: Vec<(Identifier, Identifier)> = item.levels.keys().filter_map(|saved| Some((saved.clone(), new_name(saved)?))).collect();
    for (saved, new) in old {
        if let Some(level) = item.levels.remove(&saved) {
            item.upgrade(new, level);
        }
    }
}
