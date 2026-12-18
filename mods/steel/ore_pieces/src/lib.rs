//! Ore Pieces: an ore mined with a pickaxe one tier too low drops a piece of its metal instead of nothing.
//! Gold ore with a stone pickaxe gives a gold piece; with an iron one, raw gold as always; by hand or with a
//! wooden pickaxe, nothing. Coal ore gets no piece (there's nothing below wood).
//!
//! It goes through every ore after all mods have registered (`blocks().each`), so a mod's ores get pieces
//! too, whatever the load order, as long as they're tagged `c:ores`. Pieces are per metal, not per ore: gold
//! ore and deepslate gold ore share the gold piece, and two mods' tin ores would share `tin_piece`.

use weld_mod::loot::{all, correct_tool, tool_tag, tool_tier};
use weld_mod::prelude::*;

/// The metals this mod has a picture for; another mod's metal gets the plain piece.
const DRAWN: &[&str] = &["copper", "iron", "lapis", "gold", "redstone", "diamond", "emerald", "ancient_debris"];

/// The metals that have a piece already (several ores share one).
static MADE: ModState<Vec<String>> = ModState::new(Vec::new());

pub fn register(reg: &mut Registrar) {
    reg.blocks().with_tag("c:ores").each(|reg, ore| {
        let Some(below) = ore.tier().and_then(Tier::below) else { return };
        let metal = metal(&ore.name());
        let piece = format!("ore_pieces:{metal}_piece");
        if !MADE.with(|made| made.contains(&metal)) {
            let model = if DRAWN.contains(&metal.as_str()) { format!("ore_pieces:item/{metal}_piece") } else { "ore_pieces:item/piece".to_owned() };
            let nugget = if metal == "gold" { "minecraft:gold_nugget" } else { "minecraft:iron_nugget" };
            reg.item(&format!("{metal}_piece")).copy_of("minecraft:iron_nugget").looks_like(nugget).model(&model).register();
            MADE.with(|made| made.push(metal));
        }
        reg.change_drops(
            ore,
            Loot::new()
                .when(correct_tool(), |l| l.preset(Loot::current()))
                .when(all([tool_tag("minecraft:pickaxes"), tool_tier(below)]), |l| l.item(&piece)),
        );
    });
}

/// The metal of an ore: "deepslate_gold_ore" → "gold", "nether_quartz_ore" → "quartz"; a block not named
/// `*_ore` is its own name ("ancient_debris").
fn metal(ore: &str) -> String {
    let name = ore.strip_prefix("deepslate_").or_else(|| ore.strip_prefix("nether_")).unwrap_or(ore);
    name.strip_suffix("_ore").unwrap_or(name).to_owned()
}

weld_mod::export!(register);

#[cfg(test)]
mod tests {
    use steel_registry::item_stack::ItemStack;
    use steel_registry::vanilla_items as v;
    use steel_registry::{REGISTRY, RegistryExt};
    use steel_utils::{BlockPos, Identifier};

    use crate::behavior::BlockLootContext;
    use crate::bootstrap::init_globals;
    use crate::test_support::fresh_test_world;

    /// What `ore` drops when mined with `tool` (empty for the hand), as item keys.
    fn drops(world: &std::sync::Arc<crate::world::World>, ore: &str, tool: &ItemStack) -> Vec<String> {
        let block = REGISTRY.blocks.by_key(&ore.parse::<Identifier>().unwrap()).unwrap();
        let state = REGISTRY.blocks.get_default_state_id(block);
        let ctx = BlockLootContext::new(world, BlockPos::new(0, 64, 0)).with_tool(tool);
        crate::mods::weld_api::loot::mark_player_mined(); // as a player's break does
        ctx.get_drops(state).iter().map(|s| s.item().key.to_string()).collect()
    }

    #[test]
    fn an_ore_one_tier_too_low_drops_its_piece() {
        init_globals();
        let fixture = fresh_test_world("ore_pieces_tiers");
        let w = &fixture.world;
        let held = |i| ItemStack::new(i);
        assert_eq!(drops(w, "minecraft:gold_ore", &held(&v::STONE_PICKAXE)), ["ore_pieces:gold_piece"]);
        assert_eq!(drops(w, "minecraft:gold_ore", &held(&v::IRON_PICKAXE)), ["minecraft:raw_gold"], "the right tier: as vanilla");
        assert!(drops(w, "minecraft:gold_ore", &held(&v::WOODEN_PICKAXE)).is_empty(), "two tiers too low: nothing");
        assert!(drops(w, "minecraft:gold_ore", &ItemStack::empty()).is_empty(), "by hand: nothing");
        assert!(drops(w, "minecraft:gold_ore", &held(&v::STONE_SHOVEL)).is_empty(), "not a pickaxe: nothing");
        // a golden pickaxe mines like a wooden one
        assert!(drops(w, "minecraft:gold_ore", &held(&v::GOLDEN_PICKAXE)).is_empty());
        // pieces are per metal: deepslate iron ore shares the iron piece (deepslate gold ore is Weld's own test
        // mod's, which changes it again after this mod)
        assert_eq!(drops(w, "minecraft:iron_ore", &held(&v::WOODEN_PICKAXE)), ["ore_pieces:iron_piece"]);
        assert_eq!(drops(w, "minecraft:deepslate_iron_ore", &held(&v::WOODEN_PICKAXE)), ["ore_pieces:iron_piece"]);
        assert_eq!(drops(w, "minecraft:ancient_debris", &held(&v::IRON_PICKAXE)), ["ore_pieces:ancient_debris_piece"]);
        // another mod's ore, tagged c:ores (Example Gems' ruby ore, needs iron)
        assert_eq!(drops(w, "example_gems:ruby_ore", &held(&v::STONE_PICKAXE)), ["ore_pieces:ruby_piece"]);
        assert_eq!(drops(w, "example_gems:ruby_ore", &held(&v::IRON_PICKAXE)), ["example_gems:ruby"], "its own drops kept");
    }

    #[test]
    fn ores_with_nothing_below_get_no_piece() {
        init_globals();
        for name in ["coal_piece", "quartz_piece"] {
            assert!(REGISTRY.items.by_key(&Identifier::new("ore_pieces", name)).is_none(), "{name}");
        }
        let fixture = fresh_test_world("ore_pieces_coal");
        // left as vanilla (its by-hand rule is applied by the break itself, not by its drops)
        assert_eq!(drops(&fixture.world, "minecraft:coal_ore", &ItemStack::new(&v::WOODEN_PICKAXE)), ["minecraft:coal"]);
        let coal = REGISTRY.blocks.by_key(&Identifier::vanilla_static("coal_ore")).unwrap();
        assert!(!crate::mods::weld_api::registered().unwrap().changed.contains_key(&steel_registry::RegistryEntry::id(coal)), "coal ore isn't changed");
    }

    /// Every ore this mod changes still drops what vanilla (or its mod) gives with a diamond pickaxe: its drops
    /// come through `Loot::current()`, so an ore whose drops were code instead of a loot table would lose them.
    #[test]
    fn every_changed_ore_keeps_its_drops_with_the_right_tool() {
        init_globals();
        let fixture = fresh_test_world("ore_pieces_all");
        let r = crate::mods::weld_api::registered().unwrap();
        let mut changed = 0;
        for &id in r.changed.keys() {
            let block = REGISTRY.blocks.by_id(id).unwrap();
            let got = drops(&fixture.world, &block.key.to_string(), &ItemStack::new(&v::DIAMOND_PICKAXE));
            assert!(!got.is_empty() && !got.iter().any(|k| k.starts_with("ore_pieces:")), "{}: {got:?}", block.key);
            changed += 1;
        }
        assert!(changed >= 14, "the vanilla ores with a tier below theirs: {changed}");
    }

    /// The pieces' looks: drawn metals have their own model, another mod's metal the plain piece.
    #[test]
    fn pieces_name_their_models() {
        init_globals();
        let r = crate::mods::weld_api::registered().unwrap();
        let model = |name: &str| {
            let e = r.client.iter().find(|e| e.id.namespace == "ore_pieces" && e.id.path == name).unwrap();
            e.model.as_ref().map(ToString::to_string)
        };
        assert_eq!(model("gold_piece").as_deref(), Some("ore_pieces:item/gold_piece"));
        assert_eq!(model("ruby_piece").as_deref(), Some("ore_pieces:item/piece"));
        assert_eq!(r.client.iter().filter(|e| e.id.namespace == "ore_pieces").count(), 9, "eight vanilla metals and ruby");
    }

    /// A changed vanilla ore keeps its behaviour's name, so Flint's list of what SteelMC implements stays put.
    #[cfg(feature = "test-framework")]
    #[test]
    fn a_changed_ore_reports_its_own_behaviour() {
        init_globals();
        let gold = REGISTRY.blocks.by_key(&Identifier::vanilla_static("gold_ore")).unwrap();
        assert!(!crate::behavior::BLOCK_BEHAVIORS.get_behavior(gold).type_name().contains("ModBlockBehavior"));
    }
}
