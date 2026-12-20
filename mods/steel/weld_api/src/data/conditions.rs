//! Load conditions on data files (api.md 9a): Fabric's `fabric:load_conditions` and NeoForge's
//! `neoforge:conditions`, so a file meant for a pack with another mod is skipped when that mod is missing.
//!
//! As Fabric does, a condition Weld doesn't know, or can't read, counts as met (with a warning): a mod's own
//! condition types can't stop the server. "Mods loaded" means Weld mods by id, with `-` read as `_` (Weld ids
//! have no `-`); `minecraft` is always loaded.

use serde_json::{Map, Value};
use steel_registry::Registry;
use steel_utils::Identifier;

use super::tags;

/// What conditions can see.
pub(crate) struct Ctx<'a> {
    /// The ids of the mods that registered.
    pub mods: &'a [&'a str],
    pub registry: &'a Registry,
    /// Whether the tags are resolved (`tags_populated` and `tag_empty` need them; tag files are read before).
    pub tags_ready: bool,
    pub warnings: Vec<String>,
}

/// The keys of a data file that hold conditions, which the file readers allow.
pub(crate) const KEYS: &[&str] = &["fabric:load_conditions", "neoforge:conditions"];

/// Whether the file's conditions are met (all of them, both loaders' kinds).
pub(crate) fn met(file: &Map<String, Value>, ctx: &mut Ctx<'_>) -> bool {
    let fabric = match file.get("fabric:load_conditions") {
        None => true,
        Some(Value::Array(list)) => list.iter().all(|c| fabric(c, ctx)),
        Some(one) => fabric(one, ctx),
    };
    let neoforge = match file.get("neoforge:conditions") {
        None => true,
        Some(Value::Array(list)) => list.iter().all(|c| neoforge(c, ctx)),
        Some(_) => ctx.unreadable("`neoforge:conditions` is not a list"),
    };
    fabric && neoforge
}

impl Ctx<'_> {
    fn loaded(&self, id: &str) -> bool {
        let id = id.replace('-', "_");
        id == "minecraft" || self.mods.contains(&id.as_str())
    }

    /// A condition Weld can't evaluate: met, as in Fabric, with a warning.
    fn unreadable(&mut self, why: impl Into<String>) -> bool {
        self.warnings.push(format!("{}; counted as met", why.into()));
        true
    }

    /// Whether a registry (`minecraft:item`, ...) holds an id.
    fn contains(&mut self, registry: &str, id: &str) -> bool {
        let Some(folder) = registry_folder(registry) else {
            return self.unreadable(format!("can't check the registry \"{registry}\""));
        };
        let Ok(id) = id.parse::<Identifier>() else { return self.unreadable(format!("\"{id}\" is not an id")) };
        tags::tags_of(self.registry, folder).is_some_and(|r| r.has(&id))
    }

    /// Whether a tag has entries (`None`: tags aren't resolved yet).
    fn populated(&mut self, registry: &str, tag: &str) -> bool {
        if !self.tags_ready {
            return self.unreadable("tag conditions can't be used on tag files");
        }
        let Some(folder) = registry_folder(registry) else {
            return self.unreadable(format!("can't check the tags of \"{registry}\""));
        };
        let Ok(tag) = tag.trim_start_matches('#').parse::<Identifier>() else {
            return self.unreadable(format!("\"{tag}\" is not a tag"));
        };
        tags::tags_of(self.registry, folder).and_then(|r| r.list(&tag)).is_some_and(|l| !l.is_empty())
    }
}

/// The tag folder of a registry id (`minecraft:item` is `item`).
fn registry_folder(registry: &str) -> Option<&'static str> {
    let path = registry.strip_prefix("minecraft:").unwrap_or(registry);
    tags::FOLDERS.iter().copied().find(|f| *f == path)
}

fn strings(c: &Map<String, Value>, key: &str) -> Option<Vec<String>> {
    c.get(key)?.as_array()?.iter().map(|v| v.as_str().map(str::to_owned)).collect()
}

fn fabric(c: &Value, ctx: &mut Ctx<'_>) -> bool {
    let Some(c) = c.as_object() else { return ctx.unreadable("a Fabric condition is not an object") };
    let Some(kind) = c.get("condition").and_then(Value::as_str) else {
        return ctx.unreadable("a Fabric condition has no \"condition\"");
    };
    let registry = c.get("registry").and_then(Value::as_str).unwrap_or("minecraft:item");
    let sub = |ctx: &mut Ctx<'_>, key: &str| c.get(key).and_then(Value::as_array).map(|l| l.iter().map(|v| fabric(v, ctx)).collect::<Vec<_>>());
    match kind {
        "fabric:true" => true,
        "fabric:false" => false,
        "fabric:not" => match c.get("value") {
            Some(v) => !fabric(v, ctx),
            None => ctx.unreadable("fabric:not has no \"value\""),
        },
        "fabric:and" => sub(ctx, "values").map_or_else(|| ctx.unreadable("fabric:and has no \"values\""), |r| r.iter().all(|b| *b)),
        "fabric:or" => sub(ctx, "values").map_or_else(|| ctx.unreadable("fabric:or has no \"values\""), |r| r.iter().any(|b| *b)),
        "fabric:all_mods_loaded" | "fabric:any_mods_loaded" => match strings(c, "values") {
            Some(ids) if kind == "fabric:all_mods_loaded" => ids.iter().all(|m| ctx.loaded(m)),
            Some(ids) => ids.iter().any(|m| ctx.loaded(m)),
            None => ctx.unreadable(format!("{kind} has no \"values\"")),
        },
        "fabric:registry_contains" => match strings(c, "values") {
            Some(ids) => ids.iter().all(|id| ctx.contains(registry, id)),
            None => ctx.unreadable("fabric:registry_contains has no \"values\""),
        },
        "fabric:tags_populated" => match strings(c, "values") {
            Some(t) => t.iter().all(|tag| ctx.populated(registry, tag)),
            None => ctx.unreadable("fabric:tags_populated has no \"values\""),
        },
        // Only vanilla's own feature set is on in SteelMC.
        "fabric:features_enabled" => match strings(c, "features") {
            Some(f) => f.iter().all(|f| f == "minecraft:vanilla" || f == "vanilla"),
            None => ctx.unreadable("fabric:features_enabled has no \"features\""),
        },
        other => ctx.unreadable(format!("Weld doesn't know the condition \"{other}\"")),
    }
}

fn neoforge(c: &Value, ctx: &mut Ctx<'_>) -> bool {
    let Some(c) = c.as_object() else { return ctx.unreadable("a NeoForge condition is not an object") };
    let Some(kind) = c.get("type").and_then(Value::as_str) else {
        return ctx.unreadable("a NeoForge condition has no \"type\"");
    };
    let text = |key: &str| c.get(key).and_then(Value::as_str).map(str::to_owned);
    match kind {
        "neoforge:true" => true,
        "neoforge:false" => false,
        "neoforge:not" => match c.get("value") {
            Some(v) => !neoforge(v, ctx),
            None => ctx.unreadable("neoforge:not has no \"value\""),
        },
        "neoforge:and" | "neoforge:or" => match c.get("values").and_then(Value::as_array) {
            Some(list) => {
                let r: Vec<bool> = list.iter().map(|v| neoforge(v, ctx)).collect();
                if kind == "neoforge:and" { r.iter().all(|b| *b) } else { r.iter().any(|b| *b) }
            }
            None => ctx.unreadable(format!("{kind} has no \"values\"")),
        },
        "neoforge:mod_loaded" => match text("modid") {
            Some(m) => ctx.loaded(&m),
            None => ctx.unreadable("neoforge:mod_loaded has no \"modid\""),
        },
        "neoforge:item_exists" => match text("item") {
            Some(i) => ctx.contains("minecraft:item", &i),
            None => ctx.unreadable("neoforge:item_exists has no \"item\""),
        },
        "neoforge:tag_empty" => match text("tag") {
            Some(t) => !ctx.populated("minecraft:item", &t),
            None => ctx.unreadable("neoforge:tag_empty has no \"tag\""),
        },
        other => ctx.unreadable(format!("Weld doesn't know the condition \"{other}\"")),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn check(file: Value, tags_ready: bool) -> (bool, Vec<String>) {
        crate::bootstrap::init_globals();
        let registry = Registry::new_vanilla();
        let mut ctx = Ctx { mods: &["weld_api", "example_gems"], registry: &registry, tags_ready, warnings: Vec::new() };
        let met = met(file.as_object().unwrap(), &mut ctx);
        (met, ctx.warnings)
    }

    #[test]
    fn fabric_conditions_read_like_fabric_reads_them() {
        let all = |ids: Value| json!({"fabric:load_conditions": [{"condition": "fabric:all_mods_loaded", "values": ids}]});
        assert_eq!(check(all(json!(["example-gems", "minecraft"])), false), (true, vec![]), "- reads as _");
        assert!(!check(all(json!(["create"])), false).0);
        let any = json!({"fabric:load_conditions": {"condition": "fabric:any_mods_loaded", "values": ["create", "weld_api"]}});
        assert!(check(any, false).0, "a single condition, not a list");
        let not = json!({"fabric:load_conditions": [{"condition": "fabric:not", "value": {"condition": "fabric:all_mods_loaded", "values": ["create"]}}]});
        assert!(check(not, false).0);
        let and = json!({"fabric:load_conditions": [{"condition": "fabric:and", "values": [{"condition": "fabric:true"}, {"condition": "fabric:false"}]}]});
        assert!(!check(and, false).0);
        let item = |id: &str| json!({"fabric:load_conditions": [{"condition": "fabric:registry_contains", "values": [id]}]});
        assert!(check(item("minecraft:diamond"), false).0);
        assert!(!check(item("create:brass_ingot"), false).0);
        let block = json!({"fabric:load_conditions": [{"condition": "fabric:registry_contains", "registry": "minecraft:block", "values": ["minecraft:stone"]}]});
        assert!(check(block, false).0);
        let tags = |t: &str| json!({"fabric:load_conditions": [{"condition": "fabric:tags_populated", "values": [t]}]});
        assert!(check(tags("minecraft:logs"), true).0);
        assert!(!check(tags("c:no_such_tag"), true).0);
        let (met, warnings) = check(tags("minecraft:logs"), false);
        assert!(met && warnings[0].contains("can't be used on tag files"), "{warnings:?}");
        let features = |f: &str| json!({"fabric:load_conditions": [{"condition": "fabric:features_enabled", "features": [f]}]});
        assert!(check(features("minecraft:vanilla"), false).0);
        assert!(!check(features("minecraft:trade_rebalance"), false).0);
    }

    #[test]
    fn neoforge_conditions_read_too() {
        let loaded = |m: &str| json!({"neoforge:conditions": [{"type": "neoforge:mod_loaded", "modid": m}]});
        assert!(check(loaded("example_gems"), false).0);
        assert!(!check(loaded("create"), false).0);
        let both = json!({"fabric:load_conditions": [{"condition": "fabric:true"}], "neoforge:conditions": [{"type": "neoforge:item_exists", "item": "create:brass_ingot"}]});
        assert!(!check(both, false).0, "both loaders' conditions must be met");
        let empty = json!({"neoforge:conditions": [{"type": "neoforge:not", "value": {"type": "neoforge:tag_empty", "tag": "minecraft:logs"}}]});
        assert!(check(empty, true).0);
    }

    #[test]
    fn unknown_or_broken_conditions_count_as_met_with_a_warning() {
        for file in [
            json!({"fabric:load_conditions": [{"condition": "othermod:config_enabled", "key": "x"}]}),
            json!({"fabric:load_conditions": [{"condition": "fabric:all_mods_loaded"}]}),
            json!({"neoforge:conditions": [{"type": "neoforge:something_new"}]}),
            json!({"neoforge:conditions": {"type": "neoforge:true"}}),
        ] {
            let (met, warnings) = check(file.clone(), false);
            assert!(met && warnings.len() == 1 && warnings[0].ends_with("counted as met"), "{file}: {warnings:?}");
        }
    }
}
