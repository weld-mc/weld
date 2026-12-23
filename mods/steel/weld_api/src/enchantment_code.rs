//! Enchantments' behaviour in code (step9g.md): `reg.enchantment_code("example_gems:gem_finder").on_block_broken(..)`, for
//! what SteelMC doesn't read from an enchantment's file, or what no file can say. And the lookup both forms use: the
//! level of an enchantment on what an entity wears and holds, in the slots it's for.

use steel_registry::equipment::EquipmentSlot;
use steel_registry::item_stack::ItemStack;
use steel_registry::{REGISTRY, RegistryExt as _};
use steel_utils::Identifier;

use crate::entity::Entity;
use crate::inventory::equipment::EntityEquipment as _;

use super::Registrar;
use super::events::BrokenEvent;
use super::events_ii::{DamagedEvent, EntityView, PlayerTickEvent};

#[path = "enchantment.rs"]
mod words;

/// An enchantment's behaviour (`Registrar::enchantment_code`). Each call counts by itself: nothing to finish with.
pub struct EnchantmentCode<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    name: String,
}

impl<'r, 'a> EnchantmentCode<'r, 'a> {
    pub(super) fn new(reg: &'r mut Registrar<'a>, name: &str) -> Self {
        reg.needs_enchantment(name);
        Self { reg, name: name.to_owned() }
    }
    words::code_words!();
}

/// The highest level of it on what the entity wears and holds, where it works.
fn level(entity: &dyn Entity, name: &str) -> u32 {
    let Some(it) = name.parse::<Identifier>().ok().and_then(|id| REGISTRY.enchantments.by_key(&id)) else { return 0 };
    let on = |stack: &ItemStack| if stack.is_empty() { 0 } else { stack.get_enchantment_level(&it.key).max(0).cast_unsigned() };
    let slots = EquipmentSlot::ALL.into_iter().filter(|slot| it.matching_slot(*slot));
    if let Some(player) = entity.as_player() {
        // Read while a mod runs, so a lock another thread holds isn't waited for (as `events_ii::hands_inside`).
        let inventory = (0..20).find_map(|n| {
            if n > 0 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            player.inventory.try_lock()
        });
        return inventory.map_or(0, |inv| slots.map(|slot| on(inv.get_ref(slot))).max().unwrap_or(0));
    }
    let Some(living) = entity.as_living_entity() else { return 0 };
    let mut best = 0;
    for slot in slots {
        living.with_equipment_slot(slot, &mut |stack| best = best.max(on(stack)));
    }
    best
}

impl EntityView<'_> {
    /// The level of an enchantment on what it wears or holds, in the slots the enchantment is for: `"minecraft:looting"`;
    /// the highest when several have it, 0 for none.
    #[must_use]
    pub fn enchantment(&self, name: &str) -> u32 {
        level(self.entity(), name)
    }
}

#[cfg(test)]
mod tests {
    use steel_registry::vanilla_items;

    use super::*;
    use crate::test_support::{TestPlayerBuilder, fresh_test_world};

    /// Where it's worn counts, and so does the way it was dealt.
    #[test]
    fn a_level_counts_where_the_enchantment_works() {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("enchantment_level");
        let player = TestPlayerBuilder::new(std::sync::Arc::clone(&fixture.world), "Enchanted", 4501).build();
        let mut boots = ItemStack::new(&vanilla_items::DIAMOND_BOOTS);
        boots.upgrade_enchantment(Identifier::vanilla_static("feather_falling"), 3);
        let view = |name| level(player.as_ref(), name);
        player.inventory.lock().set(EquipmentSlot::MainHand, boots.copy_with_count(1));
        assert_eq!(view("minecraft:feather_falling"), 0, "in the hand it does nothing");
        player.inventory.lock().set(EquipmentSlot::Feet, boots);
        assert_eq!((view("minecraft:feather_falling"), view("minecraft:looting"), view("no such")), (3, 0, 0));
        assert!(words::by_hand("minecraft:player_attack") && !words::by_hand("minecraft:magic"));
        let turns = words::Turns::default();
        assert_eq!((0..6).map(|_| turns.due("a".into(), 3)).collect::<Vec<_>>(), [false, false, true, false, false, true]);
    }
}
