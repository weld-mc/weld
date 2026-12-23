//! What an enchantment does in code (step9g.md), in woven mods and packages alike: this file is compiled into both. It's
//! the events a mod has anyway, with "does this player have it" asked first.

/// The hits a player deals with what they hold. Not what a mod deals (`hurt_by`), so an `.on_hit` that hurts more doesn't
/// start itself again, as long as it uses another damage type.
pub(crate) fn by_hand(damage_type: &str) -> bool {
    matches!(damage_type, "minecraft:player_attack" | "minecraft:mace_smash" | "minecraft:spear")
}

/// Counts each player's ticks; `true` every `n`th.
#[derive(Default)]
pub(crate) struct Turns(std::sync::Mutex<std::collections::HashMap<String, u32>>);

impl Turns {
    pub(crate) fn due(&self, player: String, n: u32) -> bool {
        let mut turns = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let turn = turns.entry(player).or_insert(0);
        *turn += 1;
        if *turn >= n.max(1) {
            *turn = 0;
        }
        *turn == 0
    }
}

macro_rules! code_words {
    () => {
        /// Runs about every `ticks` ticks (20 are a second) for each player who wears or holds it, with its level.
        pub fn every(self, ticks: u32, hook: impl Fn(&PlayerTickEvent<'_>, u32) + Send + Sync + 'static) -> Self {
            let (name, turns) = (self.name.clone(), words::Turns::default());
            self.reg.on_player_tick(move |ev| {
                if turns.due(ev.player_id(), ticks) {
                    let level = ev.player().enchantment(&name);
                    if level > 0 {
                        hook(ev, level);
                    }
                }
            });
            self
        }
        /// Runs when a player hits something by hand and has it, with its level. `ev.entity()` is who was hit, `ev.attacker()`
        /// the player. Shots don't count.
        pub fn on_hit(self, hook: impl Fn(&DamagedEvent<'_>, u32) + Send + Sync + 'static) -> Self {
            let name = self.name.clone();
            self.reg.on_entity_damaged(move |ev| {
                if words::by_hand(&ev.damage_type()) {
                    let level = ev.attacker().filter(|a| a.is_player()).map_or(0, |a| a.enchantment(&name));
                    if level > 0 {
                        hook(ev, level);
                    }
                }
            });
            self
        }
        /// Runs after a player who has it broke a block, with its level. A tool that broke with that block doesn't count.
        pub fn on_block_broken(self, hook: impl Fn(&BrokenEvent<'_>, u32) + Send + Sync + 'static) -> Self {
            let name = self.name.clone();
            self.reg.on_block_broken(move |ev| {
                let level = ev.player().enchantment(&name);
                if level > 0 {
                    hook(ev, level);
                }
            });
            self
        }
    };
}
pub(crate) use code_words;
