//! Enchantments from mods' data files (step9g.md, "The data files"): `data/<mod>/enchantment/<name>.json` in vanilla
//! 26.3's format, read into SteelMC's own `EnchantmentEffects` with the rules of its build code
//! (`steel-registry/build/enchantments`). A test reads all of vanilla's files and compares them with SteelMC's entries.
//!
//! SteelMC runs most of vanilla's enchantments but not every part, and leaves out what it can't do without a word. A
//! mod's file with such a part is refused, with the part named: [`Read::cannot`]. What runs where is in [`PARTS`].

use glam::DVec3;
use serde_json::{Map, Value};
use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
use steel_registry::attribute::AttributeModifierOperation;
use steel_registry::enchantment::{Enchantment, EnchantmentCost};
use steel_registry::enchantment_effect::{
    ConditionalDamageImmunityEffect, ConditionalEnchantmentEffect, CrossbowChargingSounds, DamageSourcePredicate, DamageSourceTagPredicate,
    EnchantmentAttributeEffect, EnchantmentEffectRequirements as Cond, EnchantmentEffects, EnchantmentEntityEffect as Act,
    EnchantmentEntityTarget, EnchantmentItemSet, EnchantmentTarget, EnchantmentValueEffect as Math, EntityFlagsPredicate, EntityPredicate,
    EntityTypePredicate, EntityTypeSpecificPredicate, EntityVehiclePredicate, LevelBasedValue as Level, MobEffectSelection, PlayerPredicate,
    TargetedConditionalEnchantmentEffect,
};
use steel_registry::equipment::EquipmentSlotGroup;
use steel_registry::sound_event::SoundEventRef;
use steel_registry::{Registry, RegistryExt as _, Tag, TagRef};
use steel_utils::Identifier;
use steel_utils::types::GameType;

use super::loot::{Obj, id, join, kind_of, obj};

/// A file, read.
pub(crate) struct Read {
    pub enchantment: Enchantment,
    /// What a client gets: the file itself.
    pub nbt: NbtTag,
    /// The tags it names: `(folder, tag)`.
    pub tags: Vec<(&'static str, String)>,
    /// The tags Weld makes for it, from lists of names: `(folder, tag, names)`.
    pub made: Vec<(&'static str, String, Vec<Identifier>)>,
    /// What SteelMC wouldn't do.
    pub cannot: Vec<String>,
}

/// Which conditions SteelMC reads in a part (its `enchantment_helper.rs` and `item_stack.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reads {
    /// The kinds of entity and the damage.
    Damage,
    /// The same and a chance.
    Attack,
    /// Whoever has it (or the projectile), whole, and a chance.
    Holder,
    /// The item: the enchanted one, or the ammo.
    Item,
    /// None: such an effect is skipped.
    Nothing,
    /// The part isn't run at all.
    Never,
}

const PARTS: &[(&str, Reads)] = &[
    ("damage_protection", Reads::Damage),
    ("damage_immunity", Reads::Damage),
    ("damage", Reads::Damage),
    ("smash_damage_per_fallen_block", Reads::Damage),
    ("knockback", Reads::Damage),
    ("armor_effectiveness", Reads::Damage),
    ("post_attack", Reads::Attack),
    ("post_piercing_attack", Reads::Holder),
    ("projectile_spawned", Reads::Holder),
    ("projectile_spread", Reads::Holder),
    ("projectile_count", Reads::Holder),
    ("item_damage", Reads::Item),
    ("ammo_use", Reads::Item),
    ("projectile_piercing", Reads::Item),
    ("block_experience", Reads::Nothing),
    ("fishing_luck_bonus", Reads::Nothing),
    ("fishing_time_reduction", Reads::Nothing),
    ("repair_with_xp", Reads::Nothing),
    ("attributes", Reads::Nothing),
    ("prevent_equipment_drop", Reads::Nothing),
    ("prevent_armor_change", Reads::Nothing),
    ("hit_block", Reads::Never),
    ("location_changed", Reads::Never),
    ("tick", Reads::Never),
    ("equipment_drops", Reads::Never),
    ("mob_experience", Reads::Never),
    ("trident_return_acceleration", Reads::Never),
    ("trident_sound", Reads::Never),
    ("trident_spin_attack_strength", Reads::Never),
    ("crossbow_charge_time", Reads::Never),
    ("crossbow_charging_sounds", Reads::Never),
];

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn leak_all<T>(values: Vec<T>) -> &'static [T] {
    Vec::leak(values)
}

struct Reader<'r> {
    registry: &'r Registry,
    tags: Vec<(&'static str, String)>,
    cannot: Vec<String>,
}

/// Reads one enchantment's file. An `Err` is a mistake in the file; what SteelMC can't do is in [`Read::cannot`].
pub(crate) fn read(key: &Identifier, json: &Value, registry: &Registry) -> Result<Read, String> {
    let mut r = Reader { registry, tags: Vec::new(), cannot: Vec::new() };
    let mut made = Vec::new();
    let mut o = obj(json, "")?;
    let (max_level, weight, anvil_cost) = (o.int("max_level", 0)?, o.int("weight", 0)?, o.int("anvil_cost", -1)?);
    if !(1..=255).contains(&max_level) {
        return Err("max_level: must be 1 to 255".into());
    }
    if !(1..=1024).contains(&weight) {
        return Err("weight: must be 1 to 1024".into());
    }
    if anvil_cost < 0 {
        return Err("anvil_cost: must be 0 or more".into());
    }
    let slots = list(o.need("slots")?, "slots")?
        .iter()
        .map(|s| {
            let name = s.as_str().unwrap_or_default();
            EquipmentSlotGroup::by_name(name).ok_or_else(|| format!("slots: \"{name}\" is not a slot (any, hand, mainhand, offhand, armor, head, chest, legs, feet, body, saddle)"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut set = |r: &mut Reader<'_>, o: &mut Obj<'_>, field: &'static str, folder: &'static str| -> Result<Option<Identifier>, String> {
        let Some(v) = o.get(field) else { return Ok(None) };
        Ok(Some(match r.set(v, folder, field)? {
            Set::Tag(tag) => tag,
            Set::Names(names) => {
                let tag = Identifier::new(key.namespace.to_string(), format!("weld/{}/{field}", key.path));
                made.push((folder, tag.to_string(), names));
                tag
            }
        }))
    };
    let supported = set(&mut r, &mut o, "supported_items", "item")?.ok_or("supported_items: missing")?;
    let primary = set(&mut r, &mut o, "primary_items", "item")?;
    let exclusive = set(&mut r, &mut o, "exclusive_set", "enchantment")?;
    let (min_cost, max_cost) = (cost(&mut o, "min_cost")?, cost(&mut o, "max_cost")?);
    let _ = o.get("description");
    let effects = match o.get("effects") {
        Some(v) => r.effects(v)?,
        None => EnchantmentEffects::EMPTY,
    };
    o.done()?;
    let enchantment = Enchantment {
        key: key.clone(),
        max_level: max_level.cast_unsigned(),
        min_cost,
        max_cost,
        anvil_cost,
        weight: weight.cast_unsigned(),
        slots: leak_all(slots),
        supported_items: leak(Tag::new(supported)),
        primary_items: primary.map(|t| leak(Tag::new(t))),
        exclusive_set: exclusive.map(|t| leak(Tag::new(t))),
        effects_nbt: NbtCompound::new, // the packet gets `nbt` below instead (`entries::packets`)
        effects,
    };
    Ok(Read { enchantment, nbt: to_nbt(key, json), tags: r.tags, made, cannot: r.cannot })
}

/// The text key of an enchantment's name, when its file doesn't say.
pub(crate) fn text_key(key: &Identifier) -> String {
    format!("enchantment.{}.{}", key.namespace, key.path.replace('/', "."))
}

fn list<'j>(v: &'j Value, at: &str) -> Result<&'j Vec<Value>, String> {
    v.as_array().ok_or_else(|| format!("{at}: must be a list"))
}

fn cost(o: &mut Obj<'_>, field: &'static str) -> Result<EnchantmentCost, String> {
    let mut c = obj(o.need(field)?, field)?;
    let _ = (c.need("base")?, c.need("per_level_above_first")?);
    let cost = EnchantmentCost { base: c.int("base", 0)?, per_level_above_first: c.int("per_level_above_first", 0)? };
    c.done()?;
    Ok(cost)
}

enum Set {
    Tag(Identifier),
    Names(Vec<Identifier>),
}

impl Reader<'_> {
    fn cannot(&mut self, why: String) {
        self.cannot.push(why);
    }

    fn tag<T>(&mut self, folder: &'static str, tag: &Identifier) -> TagRef<T> {
        self.tags.push((folder, tag.to_string()));
        leak(Tag::new(tag.clone()))
    }

    /// `"#tag"`, one name, or a list of names.
    fn set(&mut self, v: &Value, folder: &'static str, at: &str) -> Result<Set, String> {
        let known = |name: &str| -> Result<Identifier, String> {
            let key = id(name, at)?;
            // An enchantment may be another file's, read later: its tag says so when it isn't there.
            if folder == "item" && self.registry.items.by_key(&key).is_none() {
                return Err(format!("{at}: \"{key}\" is not an item"));
            }
            Ok(key)
        };
        match v {
            Value::String(s) if s.starts_with('#') => {
                let tag = id(&s[1..], at)?;
                self.tags.push((folder, tag.to_string()));
                Ok(Set::Tag(tag))
            }
            Value::String(s) => Ok(Set::Names(vec![known(s)?])),
            Value::Array(names) => names
                .iter()
                .map(|n| n.as_str().filter(|n| !n.starts_with('#')).ok_or_else(|| format!("{at}: a list has names, no tags")).and_then(known))
                .collect::<Result<_, _>>()
                .map(Set::Names),
            _ => Err(format!("{at}: must be a tag (\"#..\"), a name or a list of names")),
        }
    }

    fn effects(&mut self, v: &Value) -> Result<EnchantmentEffects, String> {
        let Value::Object(map) = v else { return Err("effects: must be an object".into()) };
        let mut out = EnchantmentEffects::EMPTY;
        for (name, v) in map {
            let at = format!("effects.{name}");
            let short = name.strip_prefix("minecraft:").unwrap_or(name);
            let Some((_, reads)) = PARTS.iter().copied().find(|(part, _)| *part == short) else {
                return Err(format!("{at}: vanilla has no such part"));
            };
            if reads == Reads::Never {
                self.cannot(format!("{at}: SteelMC doesn't run this part yet"));
            }
            match short {
                "damage_protection" => out.damage_protection = self.values(v, reads, &at)?,
                "damage" => out.damage = self.values(v, reads, &at)?,
                "smash_damage_per_fallen_block" => out.smash_damage_per_fallen_block = self.values(v, reads, &at)?,
                "knockback" => out.knockback = self.values(v, reads, &at)?,
                "armor_effectiveness" => out.armor_effectiveness = self.values(v, reads, &at)?,
                "item_damage" => out.item_damage = self.values(v, reads, &at)?,
                "ammo_use" => out.ammo_use = self.values(v, reads, &at)?,
                "projectile_piercing" => out.projectile_piercing = self.values(v, reads, &at)?,
                "projectile_spread" => out.projectile_spread = self.values(v, reads, &at)?,
                "projectile_count" => out.projectile_count = self.values(v, reads, &at)?,
                "trident_return_acceleration" => out.trident_return_acceleration = self.values(v, reads, &at)?,
                "fishing_time_reduction" => out.fishing_time_reduction = self.values(v, reads, &at)?,
                "fishing_luck_bonus" => out.fishing_luck_bonus = self.values(v, reads, &at)?,
                "block_experience" => out.block_experience = self.values(v, reads, &at)?,
                "mob_experience" => out.mob_experience = self.values(v, reads, &at)?,
                "repair_with_xp" => out.repair_with_xp = self.values(v, reads, &at)?,
                "damage_immunity" => out.damage_immunity = self.immunity(v, reads, &at)?,
                "equipment_drops" => out.equipment_drops = self.drops(v, reads, &at)?,
                "post_attack" => out.post_attack = self.attacks(v, reads, &at)?,
                "post_piercing_attack" => out.post_piercing_attack = self.acts(v, reads, &at, true)?,
                "projectile_spawned" => out.projectile_spawned = self.acts(v, reads, &at, false)?,
                "attributes" => out.attributes = self.attributes(v, &at)?,
                "crossbow_charge_time" => out.crossbow_charge_time = Some(self.math(v, &at, reads)?),
                "trident_spin_attack_strength" => out.trident_spin_attack_strength = Some(self.math(v, &at, reads)?),
                "crossbow_charging_sounds" => out.crossbow_charging_sounds = self.charging(v, &at)?,
                "trident_sound" => out.trident_sound = self.sounds(v, &at)?,
                "prevent_equipment_drop" => out.prevent_equipment_drop = obj(v, &at)?.done().map(|()| true)?,
                "prevent_armor_change" => out.prevent_armor_change = obj(v, &at)?.done().map(|()| true)?,
                "hit_block" => out.hit_block = !list(v, &at)?.is_empty(),
                "location_changed" => out.location_changed = !list(v, &at)?.is_empty(),
                "tick" => out.tick = !list(v, &at)?.is_empty(),
                _ => unreachable!("every name in PARTS is here"),
            }
        }
        Ok(out)
    }

    /// Reads each `{effect, requirements, ..}` of a part's list.
    fn each<T>(&mut self, v: &Value, at: &str, mut one: impl FnMut(&mut Self, &mut Obj<'_>, &str) -> Result<T, String>) -> Result<&'static [T], String> {
        let mut out = Vec::new();
        for (i, v) in list(v, at)?.iter().enumerate() {
            let at = format!("{at}[{i}]");
            let mut o = obj(v, &at)?;
            out.push(one(self, &mut o, &at)?);
            o.done()?;
        }
        Ok(leak_all(out))
    }

    fn values(&mut self, v: &Value, reads: Reads, at: &str) -> Result<&'static [ConditionalEnchantmentEffect<Math>], String> {
        self.each(v, at, |r, o, at| {
            let effect = r.math(o.need("effect")?, &join(at, "effect"), reads)?;
            Ok(ConditionalEnchantmentEffect { effect, requirements: r.requirements(o, reads, at)? })
        })
    }

    fn immunity(&mut self, v: &Value, reads: Reads, at: &str) -> Result<&'static [ConditionalDamageImmunityEffect], String> {
        self.each(v, at, |r, o, at| {
            obj(o.need("effect")?, &join(at, "effect"))?.done()?;
            Ok(ConditionalDamageImmunityEffect { requirements: r.requirements(o, reads, at)? })
        })
    }

    fn drops(&mut self, v: &Value, reads: Reads, at: &str) -> Result<&'static [TargetedConditionalEnchantmentEffect<Math>], String> {
        self.each(v, at, |r, o, at| {
            let effect = r.math(o.need("effect")?, &join(at, "effect"), reads)?;
            let enchanted = target(o, "enchanted")?;
            // vanilla's drops are always the victim's
            Ok(TargetedConditionalEnchantmentEffect { effect, enchanted, affected: EnchantmentTarget::Victim, requirements: r.requirements(o, reads, at)? })
        })
    }

    fn attacks(&mut self, v: &Value, reads: Reads, at: &str) -> Result<&'static [TargetedConditionalEnchantmentEffect<Act>], String> {
        self.each(v, at, |r, o, at| {
            let here = join(at, "effect");
            let effect = r.act(o.need("effect")?, &here)?;
            r.runs(&effect, false, &here);
            let (enchanted, affected) = (target(o, "enchanted")?, target(o, "affected")?);
            if enchanted == EnchantmentTarget::DamagingEntity {
                r.cannot(format!("{at}.enchanted: SteelMC only runs those of the attacker and the victim"));
            }
            Ok(TargetedConditionalEnchantmentEffect { effect, enchanted, affected, requirements: r.requirements(o, reads, at)? })
        })
    }

    fn acts(&mut self, v: &Value, reads: Reads, at: &str, piercing: bool) -> Result<&'static [ConditionalEnchantmentEffect<Act>], String> {
        self.each(v, at, |r, o, at| {
            let here = join(at, "effect");
            let effect = r.act(o.need("effect")?, &here)?;
            r.runs(&effect, piercing, &here);
            Ok(ConditionalEnchantmentEffect { effect, requirements: r.requirements(o, reads, at)? })
        })
    }

    /// Asks SteelMC whether it does this effect there: it depends on the values too.
    fn runs(&mut self, effect: &Act, piercing: bool, at: &str) {
        if let Act::AllOf(all) = effect {
            for (i, one) in all.iter().enumerate() {
                self.runs(one, piercing, &format!("{at}.effects[{i}]"));
            }
            return;
        }
        let runs = if piercing {
            crate::enchantment_helper::post_piercing_entity_effect_is_supported(effect)
        } else {
            crate::enchantment_helper::entity_effect_is_supported(effect)
        };
        if !runs {
            let what = match effect {
                Act::Unsupported { effect_type } => effect_type.to_string(),
                Act::ApplyImpulse { .. } if piercing => "a push that isn't straight ahead (`direction` 0, 0, z)".into(),
                Act::ApplyMobEffect { .. } => "a tag of effects in `to_apply`".into(),
                Act::PlaySound { .. } if piercing => "a sound list without sounds".into(),
                Act::PlaySound { .. } => "`play_sound` in this part".into(),
                Act::ApplyImpulse { .. } => "`apply_impulse` in this part".into(),
                Act::ApplyExhaustion { .. } => "`apply_exhaustion` in this part".into(),
                _ => "`damage_entity` in this part".into(),
            };
            self.cannot(format!("{at}: SteelMC doesn't do {what} yet"));
        }
    }

    fn attributes(&mut self, v: &Value, at: &str) -> Result<&'static [EnchantmentAttributeEffect], String> {
        self.each(v, at, |r, o, at| {
            let name = id(text(o, "attribute")?, &join(at, "attribute"))?;
            let attribute = r.registry.attributes.by_key(&name).ok_or_else(|| format!("{at}.attribute: \"{name}\" is not an attribute"))?;
            let operation = match text(o, "operation")? {
                "add_value" => AttributeModifierOperation::AddValue,
                "add_multiplied_base" => AttributeModifierOperation::AddMultipliedBase,
                "add_multiplied_total" => AttributeModifierOperation::AddMultipliedTotal,
                other => return Err(format!("{at}.operation: \"{other}\" is not add_value, add_multiplied_base or add_multiplied_total")),
            };
            Ok(EnchantmentAttributeEffect { amount: level(o.need("amount")?, &join(at, "amount"))?, attribute, id: id(text(o, "id")?, &join(at, "id"))?, operation })
        })
    }

    fn charging(&mut self, v: &Value, at: &str) -> Result<&'static [CrossbowChargingSounds], String> {
        self.each(v, at, |r, o, at| {
            let mut one = |key| o.text(key)?.map(|s| r.sound(s, &join(at, key))).transpose();
            Ok(CrossbowChargingSounds { start: one("start")?, mid: one("mid")?, end: one("end")? })
        })
    }

    fn sound(&self, name: &str, at: &str) -> Result<SoundEventRef, String> {
        let key = id(name, at)?;
        self.registry.sound_events.by_key(&key).ok_or_else(|| format!("{at}: \"{key}\" is not a sound{}", super::super::sounds::did_you_mean(name, self.registry.sound_events.iter().map(|(_, s)| &s.key))))
    }

    /// One sound or a list of them, one per level.
    fn sounds(&self, v: &Value, at: &str) -> Result<&'static [SoundEventRef], String> {
        let one = |v: &Value| v.as_str().ok_or_else(|| format!("{at}: must be a sound's name")).and_then(|s| self.sound(s, at));
        Ok(leak_all(match v {
            Value::Array(all) => all.iter().map(one).collect::<Result<_, _>>()?,
            v => vec![one(v)?],
        }))
    }

    fn math(&mut self, v: &Value, at: &str, reads: Reads) -> Result<Math, String> {
        let mut o = obj(v, at)?;
        let out = match kind_of(&mut o)? {
            "add" => Math::Add { value: part(&mut o, "value")? },
            "set" => Math::Set { value: part(&mut o, "value")? },
            "multiply" => Math::Multiply { factor: part(&mut o, "factor")? },
            "remove_binomial" => {
                if at.split('.').nth(1).is_none_or(|p| !p.contains("item_damage")) && reads != Reads::Never {
                    self.cannot(format!("{at}: SteelMC does `remove_binomial` only in `item_damage`"));
                }
                Math::RemoveBinomial { chance: part(&mut o, "chance")? }
            }
            other => return Err(format!("{at}: \"{other}\" is not add, set, multiply or remove_binomial")),
        };
        o.done()?;
        Ok(out)
    }

    fn act(&mut self, v: &Value, at: &str) -> Result<Act, String> {
        let mut o = obj(v, at)?;
        let kind = kind_of(&mut o)?;
        let out = match kind {
            "all_of" => {
                let here = join(at, "effects");
                let all = list(o.need("effects")?, &here)?;
                let all = all.iter().enumerate().map(|(i, v)| self.act(v, &format!("{here}[{i}]")).map(leak)).collect::<Result<Vec<_>, _>>()?;
                Act::AllOf(leak_all(all))
            }
            "change_item_damage" => Act::ChangeItemDamage { amount: part(&mut o, "amount")? },
            "apply_exhaustion" => Act::ApplyExhaustion { amount: part(&mut o, "amount")? },
            "apply_impulse" => {
                let (direction, coordinate_scale) = (vector(&mut o, "direction")?, vector(&mut o, "coordinate_scale")?);
                Act::ApplyImpulse { direction, coordinate_scale, magnitude: part(&mut o, "magnitude")? }
            }
            "play_sound" => {
                let sounds = self.sounds(o.need("sound")?, &join(at, "sound"))?;
                for key in ["volume", "pitch"] {
                    if o.map.get(key).is_some_and(Value::is_object) {
                        self.cannot(format!("{at}.{key}: SteelMC reads a plain number here"));
                        return Ok(Act::PlaySound { sounds, volume: 1.0, pitch: 1.0 });
                    }
                }
                Act::PlaySound { sounds, volume: o.float("volume")?, pitch: o.float("pitch")? }
            }
            "damage_entity" => {
                let name = id(text(&mut o, "damage_type")?, &join(at, "damage_type"))?;
                let damage_type = self.registry.damage_types.by_key(&name).ok_or_else(|| format!("{at}.damage_type: \"{name}\" is not a damage type"))?;
                Act::DamageEntity { min_damage: part(&mut o, "min_damage")?, max_damage: part(&mut o, "max_damage")?, damage_type }
            }
            "ignite" => Act::Ignite { duration: part(&mut o, "duration")? },
            "apply_mob_effect" => {
                let here = join(at, "to_apply");
                // A list of one is that one; more, and SteelMC would have to choose.
                let to_apply = match o.need("to_apply")? {
                    Value::Array(one) if one.len() == 1 => &one[0],
                    v => v,
                };
                let to_apply = match to_apply {
                    Value::String(tag) if tag.starts_with('#') => {
                        let tag = id(&tag[1..], &here)?;
                        self.tags.push(("mob_effect", tag.to_string()));
                        MobEffectSelection::UnsupportedTag(tag)
                    }
                    Value::String(name) => {
                        let key = id(name, &here)?;
                        MobEffectSelection::Single(self.registry.mob_effects.by_key(&key).ok_or_else(|| format!("{here}: \"{key}\" is not an effect"))?)
                    }
                    Value::Array(_) => MobEffectSelection::UnsupportedTag(Identifier::vanilla_static("several")),
                    _ => return Err(format!("{here}: must be an effect's name")),
                };
                Act::ApplyMobEffect {
                    to_apply,
                    min_duration: part(&mut o, "min_duration")?,
                    max_duration: part(&mut o, "max_duration")?,
                    min_amplifier: part(&mut o, "min_amplifier")?,
                    max_amplifier: part(&mut o, "max_amplifier")?,
                }
            }
            other => return Ok(Act::Unsupported { effect_type: named(other, at)? }),
        };
        o.done()?;
        Ok(out)
    }

    fn requirements(&mut self, o: &mut Obj<'_>, reads: Reads, at: &str) -> Result<Option<&'static Cond>, String> {
        let Some(v) = o.get("requirements") else { return Ok(None) };
        let at = join(at, "requirements");
        let cond = self.cond(v, &at)?;
        match reads {
            Reads::Never => {}
            Reads::Nothing => self.cannot(format!("{at}: SteelMC reads no conditions in this part, and skips an effect that has one")),
            _ => self.fits(&cond, reads, &at),
        }
        Ok(Some(leak(cond)))
    }

    /// Whether SteelMC can tell a condition in such a part.
    fn fits(&mut self, cond: &Cond, reads: Reads, at: &str) {
        let what = match cond {
            Cond::AllOf(terms) | Cond::AnyOf(terms) => {
                for (i, term) in terms.iter().enumerate() {
                    self.fits(term, reads, &format!("{at}.terms[{i}]"));
                }
                return;
            }
            Cond::Inverted(term) => return self.fits(term, reads, &format!("{at}.term")),
            Cond::EntityProperties { entity, predicate } => match reads {
                Reads::Damage | Reads::Attack => {
                    let state = !matches!(predicate.vehicle, EntityVehiclePredicate::Any) || predicate.flags.has_constraints();
                    let player = matches!(&predicate.type_specific, EntityTypeSpecificPredicate::Player(p) if !p.game_modes.is_empty() || p.food_level_min.is_some());
                    if !state && !player {
                        return;
                    }
                    "`entity_properties` with more than the entity's type"
                }
                Reads::Holder if *entity == EnchantmentEntityTarget::This => return,
                _ => "`entity_properties`",
            },
            Cond::DamageSourceProperties(_) if matches!(reads, Reads::Damage | Reads::Attack) => return,
            Cond::RandomChance { .. } if matches!(reads, Reads::Attack | Reads::Holder) => return,
            Cond::MatchTool { .. } if reads == Reads::Item => return,
            Cond::DamageSourceProperties(_) => "`damage_source_properties`",
            Cond::RandomChance { .. } => "`random_chance`",
            Cond::MatchTool { .. } => "`match_tool`",
            Cond::Unsupported { condition } => return self.cannot(format!("{at}: SteelMC can't tell `{condition}` for an enchantment yet")),
        };
        self.cannot(format!("{at}: SteelMC can't tell {what} in this part"));
    }

    fn cond(&mut self, v: &Value, at: &str) -> Result<Cond, String> {
        let mut o = obj(v, at)?;
        let kind = kind_of(&mut o)?;
        let out = match kind {
            "all_of" | "any_of" => {
                let here = join(at, "terms");
                let terms = list(o.need("terms")?, &here)?;
                let terms = terms.iter().enumerate().map(|(i, v)| self.cond(v, &format!("{here}[{i}]")).map(leak)).collect::<Result<Vec<_>, _>>()?;
                if kind == "all_of" { Cond::AllOf(leak_all(terms)) } else { Cond::AnyOf(leak_all(terms)) }
            }
            "inverted" => Cond::Inverted(leak(self.cond(o.need("term")?, &join(at, "term"))?)),
            "entity_properties" => {
                let entity = match text(&mut o, "entity")? {
                    "this" => EnchantmentEntityTarget::This,
                    "attacker" => EnchantmentEntityTarget::Attacker,
                    "direct_attacker" => EnchantmentEntityTarget::DirectAttacker,
                    other => return Err(format!("{at}.entity: \"{other}\" is not this, attacker or direct_attacker")),
                };
                Cond::EntityProperties { entity, predicate: self.entity(o.need("predicate")?, &join(at, "predicate"))? }
            }
            "damage_source_properties" => {
                let here = join(at, "predicate");
                let mut p = obj(o.need("predicate")?, &here)?;
                let mut tags = Vec::new();
                if let Some(v) = p.get("tags") {
                    let here = join(&here, "tags");
                    for v in list(v, &here)? {
                        let mut t = obj(v, &here)?;
                        let name = text(&mut t, "id")?;
                        let tag = id(name.strip_prefix('#').unwrap_or(name), &here)?;
                        let _ = t.need("expected")?;
                        tags.push(DamageSourceTagPredicate { tag: self.tag("damage_type", &tag), expected: t.boolean("expected", false)? });
                        t.done()?;
                    }
                }
                let is_direct = p.map.contains_key("is_direct").then(|| p.boolean("is_direct", false)).transpose()?;
                for more in p.map.keys().filter(|k| !matches!(k.as_str(), "tags" | "is_direct")) {
                    self.cannot(format!("{here}.{more}: SteelMC can't tell this for an enchantment yet"));
                }
                Cond::DamageSourceProperties(DamageSourcePredicate { tags: leak_all(tags), is_direct })
            }
            "random_chance" => {
                let here = join(at, "chance");
                let v = o.need("chance")?;
                // a loot number that hands over to the level
                let v = match v.get("type").and_then(Value::as_str) {
                    Some("minecraft:enchantment_level" | "enchantment_level") => v.get("amount").ok_or_else(|| format!("{here}.amount: missing"))?,
                    _ => v,
                };
                Cond::RandomChance { chance: level(v, &here)? }
            }
            "match_tool" => {
                let here = join(at, "predicate");
                let mut p = obj(o.need("predicate")?, &here)?;
                let items = match p.get("items") {
                    None => None,
                    Some(v) => Some(match self.set(v, "item", &join(&here, "items"))? {
                        Set::Tag(tag) => EnchantmentItemSet::Tag(leak(Tag::new(tag))),
                        Set::Names(names) => EnchantmentItemSet::Direct(leak_all(names)),
                    }),
                };
                for more in p.map.keys().filter(|k| *k != "items") {
                    self.cannot(format!("{here}.{more}: SteelMC only looks at `items` for an enchantment"));
                }
                Cond::MatchTool { items }
            }
            other => return Ok(Cond::Unsupported { condition: named(other, at)? }),
        };
        o.done()?;
        Ok(out)
    }

    fn entity(&mut self, v: &Value, at: &str) -> Result<EntityPredicate, String> {
        let Value::Object(map) = v else { return Err(format!("{at}: must be an object")) };
        let mut out = EntityPredicate {
            entity_type: EntityTypePredicate::Any,
            vehicle: EntityVehiclePredicate::Any,
            flags: EntityFlagsPredicate::any(),
            type_specific: EntityTypeSpecificPredicate::Any,
            unsupported: false,
        };
        for (key, v) in map {
            let at = join(at, key);
            match key.strip_prefix("minecraft:").unwrap_or(key) {
                "type" | "entity_type" => {
                    let name = v.as_str().ok_or_else(|| format!("{at}: must be an entity's name or a tag"))?;
                    out.entity_type = match name.strip_prefix('#') {
                        Some(tag) => EntityTypePredicate::Tag(self.tag("entity_type", &id(tag, &at)?)),
                        None => {
                            let kind = id(name, &at)?;
                            if self.registry.entity_types.by_key(&kind).is_none() {
                                return Err(format!("{at}: \"{kind}\" is not an entity"));
                            }
                            EntityTypePredicate::Type(kind)
                        }
                    };
                }
                "vehicle" => {
                    out.vehicle = if obj(v, &at)?.map.is_empty() { EntityVehiclePredicate::Present } else { EntityVehiclePredicate::Unsupported };
                    if out.vehicle == EntityVehiclePredicate::Unsupported {
                        self.cannot(format!("{at}: SteelMC only tells whether there is one (`{{}}`)"));
                    }
                }
                "flags" => {
                    let mut f = obj(v, &at)?;
                    for key in ["is_fall_flying", "is_in_water"] {
                        let set = f.map.contains_key(key).then(|| f.boolean(key, false)).transpose()?;
                        *if key == "is_in_water" { &mut out.flags.is_in_water } else { &mut out.flags.is_fall_flying } = set;
                    }
                    for more in f.map.keys().filter(|k| !matches!(k.as_str(), "is_fall_flying" | "is_in_water")) {
                        out.flags.unsupported = true;
                        self.cannot(format!("{at}.{more}: SteelMC can't tell this for an enchantment yet"));
                    }
                }
                "type_specific/player" => out.type_specific = self.player(v, &at)?,
                "type_specific" if matches!(v.get("type").and_then(Value::as_str), Some("minecraft:player" | "player")) => {
                    out.type_specific = self.player(v, &at)?;
                }
                "type_specific" => {
                    out.type_specific = EntityTypeSpecificPredicate::Unsupported;
                    self.cannot(format!("{at}: SteelMC only tells players apart for an enchantment"));
                }
                _ => {
                    out.unsupported = true;
                    self.cannot(format!("{at}: SteelMC can't tell this for an enchantment yet"));
                }
            }
        }
        Ok(out)
    }

    fn player(&mut self, v: &Value, at: &str) -> Result<EntityTypeSpecificPredicate, String> {
        let o = obj(v, at)?;
        let mut game_modes = Vec::new();
        if let Some(v) = o.map.get("gamemode") {
            for mode in list(v, &join(at, "gamemode"))? {
                game_modes.push(match mode.as_str().unwrap_or_default() {
                    "survival" => GameType::Survival,
                    "creative" => GameType::Creative,
                    "adventure" => GameType::Adventure,
                    "spectator" => GameType::Spectator,
                    other => return Err(format!("{at}.gamemode: \"{other}\" is not a game mode")),
                });
            }
        }
        let mut food_level_min = None;
        if let Some(v) = o.map.get("food") {
            let least = v.pointer("/level/min").and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok());
            let only = v.as_object().is_some_and(|f| f.len() == 1) && v["level"].as_object().is_some_and(|l| l.len() == 1);
            if least.is_none() || !only {
                self.cannot(format!("{at}.food: SteelMC only reads the least level (`{{\"level\": {{\"min\": 7}}}}`)"));
            }
            food_level_min = least;
        }
        let mut unsupported = false;
        for more in o.map.keys().filter(|k| !matches!(k.as_str(), "gamemode" | "food" | "type")) {
            unsupported = true;
            self.cannot(format!("{at}.{more}: SteelMC can't tell this for an enchantment yet"));
        }
        Ok(EntityTypeSpecificPredicate::Player(PlayerPredicate { game_modes: leak_all(game_modes), food_level_min, unsupported }))
    }
}

fn text<'j>(o: &mut Obj<'j>, key: &'static str) -> Result<&'j str, String> {
    let at = o.at(key);
    o.text(key)?.ok_or_else(|| format!("{at}: missing"))
}

/// A type Weld has no reader for: an identifier at least.
fn named(kind: &str, at: &str) -> Result<Identifier, String> {
    let full = if kind.contains(':') { kind.to_owned() } else { format!("minecraft:{kind}") };
    id(&full, &join(at, "type"))
}

fn target(o: &mut Obj<'_>, key: &'static str) -> Result<EnchantmentTarget, String> {
    match text(o, key)? {
        "attacker" => Ok(EnchantmentTarget::Attacker),
        "damaging_entity" => Ok(EnchantmentTarget::DamagingEntity),
        "victim" => Ok(EnchantmentTarget::Victim),
        other => Err(format!("{}: \"{other}\" is not attacker, damaging_entity or victim", o.at(key))),
    }
}

fn vector(o: &mut Obj<'_>, key: &'static str) -> Result<DVec3, String> {
    let at = o.at(key);
    match list(o.need(key)?, &at)?.iter().map(Value::as_f64).collect::<Option<Vec<_>>>().as_deref() {
        Some(&[x, y, z]) => Ok(DVec3::new(x, y, z)),
        _ => Err(format!("{at}: must be three numbers")),
    }
}

/// A field that is a value by level.
fn part(o: &mut Obj<'_>, key: &'static str) -> Result<&'static Level, String> {
    let at = o.at(key);
    level(o.need(key)?, &at)
}

fn level(v: &Value, at: &str) -> Result<&'static Level, String> {
    if let Some(n) = v.as_f64() {
        return Ok(leak(Level::Constant(n as f32)));
    }
    let mut o = obj(v, at)?;
    let out = match kind_of(&mut o)? {
        "clamped" => {
            let (value, min, max) = (part(&mut o, "value")?, o.float("min")?, o.float("max")?);
            if min > max {
                return Err(format!("{at}: `min` is more than `max`"));
            }
            Level::Clamped { value, min, max }
        }
        "exponent" => Level::Exponent { base: part(&mut o, "base")?, power: part(&mut o, "power")? },
        "fraction" => Level::Fraction { numerator: part(&mut o, "numerator")?, denominator: part(&mut o, "denominator")? },
        "levels_squared" => Level::LevelsSquared { added: o.float("added")? },
        "linear" => Level::Linear { base: o.float("base")?, per_level_above_first: o.float("per_level_above_first")? },
        "lookup" => {
            let here = join(at, "values");
            let values = list(o.need("values")?, &here)?.iter().map(|v| v.as_f64().map(|f| f as f32)).collect::<Option<Vec<_>>>();
            Level::Lookup { values: leak_all(values.ok_or_else(|| format!("{here}: must be numbers"))?), fallback: part(&mut o, "fallback")? }
        }
        other => return Err(format!("{at}: \"{other}\" is not clamped, exponent, fraction, levels_squared, linear or lookup")),
    };
    o.done()?;
    Ok(leak(out))
}

// ---- The file as a client reads it ----

/// How numbers inside a value are sent: the client's readers want the right kind (SteelMC's `build/enchantments/nbt.rs`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum As {
    Is,
    Float,
    Double,
    /// A value by level.
    Level,
    /// A random number.
    Provider,
    /// `{min, max}` in doubles.
    Bounds,
    Movement,
}

fn to_nbt(key: &Identifier, json: &Value) -> NbtTag {
    let mut file: Map<String, Value> = json.as_object().cloned().unwrap_or_default();
    file.retain(|k, _| !super::conditions::KEYS.contains(&k.as_str()));
    file.entry("description").or_insert_with(|| serde_json::json!({ "translate": text_key(key) }));
    nbt(&Value::Object(file), As::Is)
}

/// Any JSON as NBT, a number with a point as a float.
pub(crate) fn plain_nbt(v: &Value) -> NbtTag {
    nbt(v, As::Is)
}

fn nbt(v: &Value, how: As) -> NbtTag {
    match v {
        Value::Null => NbtTag::String("".into()), // refused by the reader before this
        Value::Bool(b) => NbtTag::Byte(i8::from(*b)),
        Value::String(s) => NbtTag::String(s.as_str().into()),
        Value::Number(n) => {
            let real = n.as_f64().unwrap_or_default();
            match how {
                As::Float | As::Level | As::Provider => NbtTag::Float(real as f32),
                As::Double | As::Bounds => NbtTag::Double(real),
                As::Is | As::Movement => match n.as_i64() {
                    Some(n) => i32::try_from(n).map_or(NbtTag::Long(n), NbtTag::Int),
                    None => NbtTag::Float(real as f32),
                },
            }
        }
        Value::Array(all) if all.is_empty() => NbtTag::List(NbtList::Empty),
        Value::Array(all) => NbtTag::List(NbtList::from(all.iter().map(|v| nbt(v, how)).collect::<Vec<_>>())),
        Value::Object(map) => {
            let kind = map.get("type").and_then(Value::as_str).unwrap_or_default();
            let kind = kind.strip_prefix("minecraft:").unwrap_or(kind);
            let mut out = NbtCompound::new();
            for (key, v) in map {
                out.insert(key.as_str(), nbt(v, inside(how, kind, key)));
            }
            NbtTag::Compound(out)
        }
    }
}

/// How a field's numbers are sent, inside something sent as `how` of type `kind`.
fn inside(how: As, kind: &str, key: &str) -> As {
    match how {
        As::Level => match key {
            "value" | "base" | "power" | "numerator" | "denominator" | "fallback" => As::Level,
            "min" | "max" | "added" | "per_level_above_first" | "values" => As::Float,
            _ => As::Is,
        },
        As::Provider if key != "type" => As::Float,
        As::Bounds if matches!(key, "min" | "max") => As::Double,
        As::Movement => As::Bounds,
        As::Provider | As::Bounds => As::Is,
        As::Is | As::Float | As::Double => match (kind, key) {
            ("apply_impulse", "direction" | "coordinate_scale") | ("explode", "offset") => As::Double,
            ("apply_impulse", "magnitude")
            | ("explode", "radius" | "knockback_multiplier")
            | ("change_item_damage" | "apply_exhaustion", "amount")
            | ("damage_entity", "min_damage" | "max_damage")
            | ("ignite", "duration")
            | ("apply_mob_effect", "min_duration" | "max_duration" | "min_amplifier" | "max_amplifier")
            | ("add" | "set" | "clamped", "value")
            | ("multiply", "factor")
            | ("remove_binomial", "chance")
            | ("replace_disk", "radius" | "height")
            | ("exponent", "base" | "power")
            | ("fraction", "numerator" | "denominator")
            | ("lookup", "fallback") => As::Level,
            ("play_sound", "volume" | "pitch") | ("spawn_particles", "speed") => As::Provider,
            ("clamped", "min" | "max") | ("levels_squared", "added") | ("linear", "base" | "per_level_above_first") | ("lookup", "values") => As::Float,
            (_, "minecraft:movement" | "movement") => As::Movement,
            // `random_chance`, an attribute's amount: a value by level where a bare whole number is fine too
            _ => As::Is,
        },
    }
}
