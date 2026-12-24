//! The content bundle (design, phase2 §3, "Weld Client v1"): one zip per server that Weld Client
//! installs. It holds the content list (`weld/content.json`: every modded block and item in
//! registration order) and the mods' assets, plus a `pack.mcmeta`, so the same file is also a
//! resource pack.
//!
//! The zip is built to be **deterministic**: entries sorted by name, a fixed date, no extra fields,
//! and stored rather than compressed (PNGs are compressed already, and the connection compresses
//! the rest). So the same content always gives the same bytes, and its SHA-256 is its identity: a
//! client with that hash has exactly this server's content, in this order.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::OnceLock;

use sha2::{Digest as _, Sha256};
use steel_utils::Identifier;
use steel_utils::version::RESOURCE_PACK_VERSION;

use crate::mods::ASSETS;

use super::settings::PatchEntry;
use super::{Kind, Registered};

/// The component values each modded item's client copy needs (`settings::item_patch`), by item id.
pub type Patches = BTreeMap<Identifier, Vec<PatchEntry>>;

static PATCHES: OnceLock<Result<Patches, String>> = OnceLock::new();

/// Encodes every item's changed components, once (they need the finished registry). The start check calls
/// it, so a failure stops the server at start, with the item named; `None` until the registry is built.
pub fn patches() -> Option<&'static Result<Patches, String>> {
    let registered = super::registered()?;
    Some(PATCHES.get_or_init(|| {
        use steel_registry::{REGISTRY, RegistryExt as _};
        let mut out = Patches::new();
        for e in registered.client.iter().filter(|e| !e.components.is_empty()) {
            let item = REGISTRY.items.by_key(&e.id).ok_or_else(|| format!("item \"{}\" isn't registered", e.id))?;
            let patch = super::settings::item_patch(item, &e.components, &REGISTRY.data_components)
                .map_err(|why| format!("item \"{}\": {why}", e.id))?;
            out.insert(e.id.clone(), patch);
        }
        Ok(out)
    }))
}

/// A built bundle: its bytes and their SHA-256.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    pub bytes: Vec<u8>,
    pub sha256: [u8; 32],
    /// The layout's version (`Registered::bundle_format`). A client that only reads older formats asks
    /// for an update instead of downloading.
    pub format: u32,
}

impl Bundle {
    /// The hash as lowercase hex, the way files and logs name a bundle.
    #[must_use]
    pub fn hex(&self) -> String {
        hex(&self.sha256)
    }
}

static BUNDLE: OnceLock<Bundle> = OnceLock::new();

/// This server's bundle, built once from what was registered and the mods' assets; `None` until the
/// registry has been built.
#[must_use]
pub fn bundle() -> Option<&'static Bundle> {
    if let Some(b) = BUNDLE.get() {
        return Some(b);
    }
    let registered = super::registered()?;
    Some(BUNDLE.get_or_init(|| {
        let assets = assets(registered);
        let patches = match patches() {
            Some(Ok(p)) => p,
            Some(Err(why)) => panic!("Weld: the content bundle can't be built: {why}"),
            None => unreachable!("the registry is built"),
        };
        build(registered, patches, &assets)
    }))
}

/// The woven mods' embedded assets, then each package's.
pub(crate) fn assets(registered: &Registered) -> Vec<(&str, &[u8])> {
    let mut assets: Vec<(&str, &[u8])> = ASSETS.to_vec();
    for p in &registered.packages {
        assets.extend(p.assets.iter().map(|(path, bytes)| (path.as_str(), bytes.as_slice())));
    }
    assets
}

/// Builds the bundle from a registration and the mods' assets (paths like
/// `assets/<mod>/textures/block/x.png`).
#[must_use]
pub fn build(registered: &Registered, patches: &Patches, assets: &[(&str, &[u8])]) -> Bundle {
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    // The mobs' models and animations are in the content list, already read.
    for (path, bytes) in assets.iter().filter(|(path, _)| !path.contains("/geo/") && !path.contains("/animations/")) {
        files.insert((*path).to_owned(), bytes.to_vec());
    }
    files.insert("pack.mcmeta".into(), pack_mcmeta().into_bytes());
    files.insert("weld/content.json".into(), content_json(registered, patches).into_bytes());
    // Item definitions for items that name their model, where the mod ships none.
    for e in registered.client.iter().filter(|e| e.kind == Kind::Item) {
        let Some(model) = &e.model else { continue };
        let path = format!("assets/{}/items/{}.json", e.id.namespace, e.id.path);
        files.entry(path).or_insert_with(|| item_definition(model).into_bytes());
    }
    super::block_set::add_files(registered, &mut files);
    super::gear::add_files(registered, &mut files);
    // Blockstates of blocks with states of their own, where the mod ships only models.
    for e in &registered.client {
        let Some(own) = &e.own else { continue };
        let path = format!("assets/{}/blockstates/{}.json", e.id.namespace, e.id.path);
        if !files.contains_key(&path)
            && let Some(made) = super::own_states::blockstate(&e.id, own, |model| files.contains_key(&format!("assets/{}/models/block/{model}.json", e.id.namespace)))
        {
            files.insert(path, made.to_string().into_bytes());
        }
    }
    // The mods' client parts (format 7), each under its mod's id.
    for c in &registered.code {
        files.insert(format!("weld/code/{}.wasm", c.owner), c.wasm.to_vec());
    }
    // Names a mod doesn't translate itself: from what it registered.
    for (namespace, lang) in missing_names(registered, &files) {
        files.insert(format!("assets/{namespace}/lang/en_us.json"), lang.into_bytes());
    }
    super::sounds::add_files(registered, &mut files);
    super::particles::add_files(registered, &mut files);
    super::attributes::add_files(registered, &mut files);
    super::effects::add_files(registered, &mut files);
    super::mobs::add_files(registered, &mut files);
    super::dimensions::portal::add_files(registered, &mut files);
    super::data::entries::add_files(&registered.data, &mut files);
    let bytes = zip_stored(&files);
    let sha256 = Sha256::digest(&bytes).into();
    Bundle { bytes, sha256, format: registered.bundle_format() }
}

/// An item definition drawing the item with one model, as vanilla's own simple items do.
fn item_definition(model: &Identifier) -> String {
    format!("{{\n  \"model\": {{\n    \"type\": \"minecraft:model\",\n    \"model\": {}\n  }}\n}}\n", json_text(&model.to_string()))
}

fn pack_mcmeta() -> String {
    let (major, minor) = pack_version(RESOURCE_PACK_VERSION);
    format!(
        "{{\n  \"pack\": {{\n    \"description\": \"Content of a server built with Weld\",\n    \
         \"min_format\": [{major}, {minor}],\n    \"max_format\": [{major}, {minor}]\n  }}\n}}\n"
    )
}

/// `"75.0"` → (75, 0); a plain `"75"` → (75, 0).
fn pack_version(text: &str) -> (u32, u32) {
    let mut parts = text.split('.').map(|p| p.parse().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
}

/// One `en_us.json` per namespace that has modded entries but no language file of its own.
fn missing_names(registered: &Registered, files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, String> {
    let mut by_namespace: BTreeMap<String, Vec<(String, &str)>> = BTreeMap::new();
    for e in &registered.client {
        let key = match e.kind {
            Kind::Block => format!("block.{}.{}", e.id.namespace, e.id.path),
            // A block item uses its block's name.
            Kind::Item if e.block_item => continue,
            Kind::Item => format!("item.{}.{}", e.id.namespace, e.id.path),
        };
        by_namespace.entry(e.id.namespace.to_string()).or_default().push((key, &e.name));
    }
    by_namespace
        .into_iter()
        .filter(|(ns, _)| !files.contains_key(&format!("assets/{ns}/lang/en_us.json")))
        .map(|(ns, names)| {
            let mut out = String::from("{\n");
            for (i, (key, name)) in names.iter().enumerate() {
                let comma = if i + 1 < names.len() { "," } else { "" };
                let _ = writeln!(out, "  {}: {}{comma}", json_text(key), json_text(name));
            }
            out.push_str("}\n");
            (ns, out)
        })
        .collect()
}

/// What a block shows (format 11), `, "shows": [..]`; nothing for one that shows nothing.
fn shows_json(registered: &Registered, block: &Identifier) -> String {
    let Some(kept) = registered.kept.values().find(|k| k.key() == block).filter(|k| !k.layout.shows.is_empty()) else { return String::new() };
    let shows = kept.layout.shows.iter().map(|s| {
        let [x, y, z] = s.at.map(json_number);
        format!("{{ \"x\": {x}, \"y\": {y}, \"z\": {z}, \"size\": {}, \"flat\": {}, \"spins\": {} }}", json_number(s.size), s.flat, s.spins)
    });
    format!(", \"shows\": [{}]", shows.collect::<Vec<_>>().join(", "))
}

/// A block's sounds (format 12), `, "sounds": {..}`; nothing for one that sounds as the block it copies.
fn sounds_json(registered: &Registered, block: &Identifier) -> String {
    let Some((_, s)) = registered.block_sounds.iter().find(|(id, _)| id == block) else { return String::new() };
    let five = super::sounds::five(s).map(|(name, sound)| format!("\"{name}\": {}", json_text(&sound.key.to_string()))).join(", ");
    format!(", \"sounds\": {{ {five}, \"volume\": {}, \"pitch\": {} }}", json_number(s.volume), json_number(s.pitch))
}

/// The content list Weld Client registers from: every modded block and item in registration
/// order, so the client gets the same ids, plus vanilla's counts and the game version, so a
/// client whose ids would differ can tell.
#[must_use]
pub fn content_json(registered: &Registered, patches: &Patches) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"bundle_format\": {},", registered.bundle_format());
    let _ = writeln!(out, "  \"minecraft\": {},", json_text(steel_utils::MC_VERSION));
    let _ = writeln!(out, "  \"vanilla_blocks\": {},", registered.vanilla_blocks);
    let _ = writeln!(out, "  \"vanilla_states\": {},", registered.vanilla_states);
    let _ = writeln!(out, "  \"vanilla_items\": {},", registered.vanilla_items);
    // Format 5: the mod screens, and vanilla's menu type count their ids follow (bug M1).
    if !registered.menus.is_empty() {
        let menus = registered.menus.iter().enumerate().map(|(i, m)| {
            let mut json = menu_json(&m.layout);
            // Format 10: only when it has any, so older formats stay as they were.
            if registered.kept.values().any(|k| k.menu == Some(i) && k.layout.holds) || registered.bags.values().any(|b| b.menu == i) {
                json["no_containers"] = true.into();
            }
            json
        });
        let menus: Vec<serde_json::Value> = menus.collect();
        let _ = writeln!(out, "  \"vanilla_menu_types\": {},", registered.vanilla_menu_types);
        let _ = writeln!(out, "  \"menus\": {},", serde_json::Value::Array(menus));
    }
    // Format 18: the extra slots, whose screen is one of the menus, and what goes in them.
    if !registered.slots.defs.is_empty() {
        let _ = writeln!(out, "  \"worn\": {},", worn_json(&registered.slots));
    }
    // Format 11: the number of `weld:block`, the type of the blocks that show items (bug F17).
    if registered.kept.values().any(|k| !k.layout.shows.is_empty()) {
        let _ = writeln!(out, "  \"vanilla_block_entity_types\": {},", registered.vanilla_block_entity_types);
    }
    // Format 20: the vanilla blocks a mod keeps something in: they take the click, and pistons leave them.
    let mut kept: Vec<_> = registered.kept.iter().filter(|(id, _)| **id < registered.vanilla_blocks).collect();
    if !kept.is_empty() {
        kept.sort_unstable_by_key(|(id, _)| **id);
        let names: Vec<String> = kept.iter().map(|(_, k)| k.key().to_string()).collect();
        let _ = writeln!(out, "  \"vanilla_kept\": {},", serde_json::json!(names));
    }
    // Format 12: the mods' sounds, and vanilla's count their numbers follow (bug G1).
    if !registered.sounds.is_empty() {
        let sounds = registered.sounds.iter().map(|s| serde_json::json!({ "id": s.id.to_string(), "range": s.range }));
        let _ = writeln!(out, "  \"vanilla_sound_events\": {},", registered.vanilla_sound_events);
        let _ = writeln!(out, "  \"sounds\": {},", serde_json::Value::Array(sounds.collect()));
    }
    // Format 13: the mods' particles, as sounds.
    if !registered.particles.is_empty() {
        let _ = writeln!(out, "  \"vanilla_particle_types\": {},", registered.vanilla_particle_types);
        let particles = registered.particles.iter().map(|p| {
            let l = &p.look;
            format!(
                "{{ \"id\": {}, \"size\": {}, \"lasts\": {}, \"gravity\": {}, \"glows\": {}, \"fades\": {}, \"tint\": {}, \"collides\": {}, \"always_shown\": {} }}",
                json_text(&p.id.to_string()), json_number(l.size), l.lasts, json_number(l.gravity), l.glows, l.fades, l.tint & 0xFF_FF_FF, l.collides, l.always_shown
            )
        });
        let _ = writeln!(out, "  \"particles\": [{}],", particles.collect::<Vec<_>>().join(", "));
    }
    // Format 14: the mods' attributes, and vanilla's with another range.
    out += &super::attributes::json(registered, registered.vanilla_attributes);
    // Format 15: the mods' effects and potions.
    out += &super::effects::json(registered);
    // Format 17: the mods' mobs.
    out += &super::mobs::json(registered);
    // Format 6: the HUD templates and keys, each list in the order its payloads number them.
    if !registered.huds.is_empty() {
        let huds: Vec<serde_json::Value> = registered.huds.iter().map(|h| hud_json(&h.layout)).collect();
        let _ = writeln!(out, "  \"hud\": {},", serde_json::Value::Array(huds));
    }
    if !registered.keys.is_empty() {
        let keys: Vec<serde_json::Value> = registered.keys.iter().map(|k| key_json(registered, k)).collect();
        let _ = writeln!(out, "  \"keys\": {},", serde_json::Value::Array(keys));
    }
    // Format 7: the mods' client parts, in load order, with what Weld Client shows when it asks the player.
    if !registered.code.is_empty() {
        let code: Vec<serde_json::Value> = registered.code.iter().map(code_json).collect();
        let _ = writeln!(out, "  \"code\": {},", serde_json::Value::Array(code));
    }
    let _ = writeln!(out, "  \"entries\": [");
    for (i, e) in registered.client.iter().enumerate() {
        let kind = match e.kind {
            Kind::Block => "block",
            Kind::Item if e.block_item => "block_item",
            Kind::Item if e.egg_of.is_some() => "spawn_egg",
            Kind::Item => "item",
        };
        let comma = if i + 1 < registered.client.len() { "," } else { "" };
        // Format 2: a block's own settings (`ClientBlock`), as the server has them.
        // Format 8's `used`, format 9's `immovable` and format 10's `holds_items` only when true, so older formats stay as they were.
        let block = e.block.map_or_else(String::new, |b| {
            format!(
                ", \"block\": {{ \"destroy_time\": {}, \"explosion_resistance\": {}, \"friction\": {}, \"requires_tool\": {}{}{}{}{}{} }}",
                json_number(b.destroy_time),
                json_number(b.explosion_resistance),
                json_number(b.friction),
                b.requires_tool,
                if b.used { ", \"used\": true" } else { "" },
                if b.immovable { ", \"immovable\": true" } else { "" },
                if b.holds_items { ", \"holds_items\": true" } else { "" },
                shows_json(registered, &e.id),
                sounds_json(registered, &e.id)
            )
        });
        // Format 3: an item's components beyond its copy_of's, and a block's own light.
        let components = match patches.get(&e.id).filter(|p| !p.is_empty()) {
            None => String::new(),
            Some(patch) => {
            let list = patch.iter().map(|(key, value)| match value {
                Some(bytes) => format!("{}: {}", json_text(&key.to_string()), json_text(&base64(bytes))),
                None => format!("{}: null", json_text(&key.to_string())),
            });
            format!(", \"components\": {{ {} }}", list.collect::<Vec<_>>().join(", "))
            }
        };
        let light = e.light.as_ref().map_or_else(String::new, |l| {
            let when = l.when.iter().map(|(p, v, level)| format!("[{}, {}, {level}]", json_text(p), json_text(v)));
            format!(", \"light\": {{ \"base\": {}, \"when\": [{}] }}", l.base, when.collect::<Vec<_>>().join(", "))
        });
        // Format 17: whom a spawn egg makes.
        let egg = e.egg_of.as_ref().map_or_else(String::new, |mob| format!(", \"mob\": {}", json_text(&mob.to_string())));
        // Format 20: the block an item with a name of its own places; a block's own states and shapes.
        let places = e.places.as_ref().map_or_else(String::new, |block| format!(", \"places\": {}", json_text(&block.to_string())));
        let throws = if registered.thrown.contains_key(&e.id) { ", \"thrown\": true" } else { "" };
        let own = e.own.as_ref().map_or_else(String::new, |own| format!(", \"own\": {own}"));
        let holds = if registered.bags.values().any(|b| b.own.as_ref() == Some(&e.id)) { ", \"holds_items\": true" } else { "" };
        let _ = writeln!(
            out,
            "    {{ \"kind\": \"{kind}\", \"id\": {}, \"copy_of\": {}, \"looks_like\": {}, \"name\": {}{block}{light}{components}{egg}{places}{throws}{own}{holds} }}{comma}",
            json_text(&e.id.to_string()),
            json_text(&e.copy_of.to_string()),
            json_text(&e.looks_like.to_string()),
            json_text(&e.name)
        );
    }
    // Format 4: each mod's creative tab; left out when there are none, so older formats stay as they were.
    if registered.tabs.is_empty() {
        let _ = writeln!(out, "  ]");
    } else {
        let _ = writeln!(out, "  ],");
        let _ = writeln!(out, "  \"tabs\": [");
        for (i, t) in registered.tabs.iter().enumerate() {
            let comma = if i + 1 < registered.tabs.len() { "," } else { "" };
            let items = t.items.iter().map(|id| json_text(&id.to_string())).collect::<Vec<_>>().join(", ");
            let _ = writeln!(
                out,
                "    {{ \"mod\": {}, \"icon\": {}, \"name\": {}, \"items\": [{items}] }}{comma}",
                json_text(t.owner),
                json_text(&t.icon.to_string()),
                json_text(&t.name)
            );
        }
        let _ = writeln!(out, "  ]");
    }
    let _ = writeln!(out, "}}");
    out
}

/// A client part as Weld Client reads it (`ContentList.Code`): its module is `weld/code/<mod>.wasm`, and the hash
/// keys the player's trust (a changed module asks again).
fn code_json(c: &super::ClientCode) -> serde_json::Value {
    serde_json::json!({
        "mod": c.owner,
        "name": c.name,
        "version": c.version,
        "source": c.source,
        "sha256": hex(&Sha256::digest(&c.wasm)),
        "size": c.wasm.len(),
    })
}

/// A HUD template as Weld Client reads it (`ContentList.Hud`).
fn hud_json(l: &super::hud::HudLayout) -> serde_json::Value {
    use super::hud::HudKind;
    let mut h = serde_json::json!({ "id": l.id.to_string(), "anchor": l.anchor.name(), "x": l.x, "y": l.y });
    match &l.kind {
        HudKind::Bar { sprite } => {
            h["kind"] = "bar".into();
            h["sprite"] = sprite.to_string().into();
        }
        HudKind::Text { max_chars } => {
            h["kind"] = "text".into();
            h["max_chars"] = (*max_chars).into();
        }
        HudKind::Icon { sprite } => {
            h["kind"] = "icon".into();
            h["sprite"] = sprite.to_string().into();
        }
    }
    h
}

/// A key as Weld Client reads it (`ContentList.Key`): its category is named after its mod, as its creative
/// tab is (else the raw translation key shows).
fn key_json(registered: &Registered, k: &super::keys::KeyDef) -> serde_json::Value {
    let owner = k.owner.id();
    let category = registered.tabs.iter().find(|t| t.owner == owner).map_or_else(|| super::title_case(owner), |t| t.name.clone());
    serde_json::json!({ "id": k.id.to_string(), "name": k.name, "default": k.default, "category": category })
}

/// The HUD sprites a mod names in its own namespace but doesn't ship (bug H4): each would draw as a
/// missing-texture square. Vanilla's (`minecraft:`) aren't checked.
#[must_use]
pub fn missing_sprites(registered: &Registered, assets: &[&str]) -> Vec<String> {
    use super::hud::HudKind;
    registered
        .huds
        .iter()
        .filter_map(|h| match &h.layout.kind {
            HudKind::Bar { sprite } | HudKind::Icon { sprite } if sprite.namespace != "minecraft" => {
                let path = format!("assets/{}/textures/gui/sprites/{}.png", sprite.namespace, sprite.path);
                (!assets.contains(&path.as_str())).then(|| format!("hud \"{}\": its sprite {sprite} has no {path}", h.layout.id))
            }
            _ => None,
        })
        .collect()
}

/// Every asset path the bundle will hold: the woven mods' and each package's.
#[must_use]
pub fn asset_paths(registered: &Registered) -> Vec<&str> {
    let mut paths: Vec<&str> = ASSETS.iter().map(|(p, _)| *p).collect();
    for p in &registered.packages {
        paths.extend(p.assets.iter().map(|(path, _)| path.as_str()));
    }
    paths
}

/// The extra slots as Weld Client reads them (`ContentList.Worn`): for their screen, the tooltip and a right-click.
fn worn_json(slots: &super::worn::Slots) -> serde_json::Value {
    let defs: Vec<_> = slots
        .defs
        .iter()
        .map(|d| {
            let icon = d.icon.as_ref().map(ToString::to_string);
            serde_json::json!({ "name": d.name, "display": d.display, "icon": icon, "count": d.count, "tag": d.tag.to_string() })
        })
        .collect();
    let items: Vec<_> = slots
        .wearable()
        .map(|(def, how)| {
            let modifiers: Vec<_> = how
                .modifiers
                .iter()
                .map(|(a, how, amount)| serde_json::json!({ "attribute": a.key.to_string(), "how": how.name(), "amount": amount }))
                .collect();
            let effects: Vec<_> = how.effects.iter().map(|(e, level)| serde_json::json!({ "effect": e.key.to_string(), "level": level + 1 })).collect();
            let mut item = serde_json::json!({ "item": how.item.to_string(), "slot": slots.defs[def].name, "only_one": how.spec.only_one, "glides": how.spec.glides, "modifiers": modifiers, "effects": effects });
            if !how.spec.drawn.is_empty() {
                let drawn = how.spec.drawn.iter().map(|d| serde_json::json!({ "part": d.part.name(), "x": d.at[0], "y": d.at[1], "z": d.at[2], "size": d.scale, "turned": d.turned }));
                item["drawn"] = drawn.collect();
            }
            if let Some(wings) = &how.wings {
                item["wings"] = wings.to_string().into();
            }
            item
        })
        .collect();
    serde_json::json!({ "slots": defs, "items": items })
}

/// A mod screen's layout as Weld Client reads it (`ContentList.Menu`): positions are where items are drawn.
fn menu_json(l: &super::menus::Layout) -> serde_json::Value {
    use super::menus::{Accepts, Fill, Towards};
    let slots: Vec<_> = l
        .slots
        .iter()
        .map(|s| {
            let (accepts, id) = match &s.accepts {
                Accepts::Anything => ("any", None),
                Accepts::Nothing => ("nothing", None),
                Accepts::Item(id) => ("item", Some(id.to_string())),
                Accepts::Tag(t) => ("tag", Some(t.to_string())),
            };
            serde_json::json!({ "name": s.name, "x": s.x, "y": s.y, "accepts": accepts, "accepts_id": id })
        })
        .collect();
    let routes: Vec<_> = l
        .routes
        .iter()
        .map(|r| serde_json::json!({ "from": r.from, "to": r.to, "fill": if r.fill == Fill::Forward { "forward" } else { "backward" } }))
        .collect();
    let progress: Vec<_> = l
        .progress
        .iter()
        .map(|p| {
            let towards = match p.towards {
                Towards::Right => "right",
                Towards::Left => "left",
                Towards::Up => "up",
                Towards::Down => "down",
            };
            serde_json::json!({ "name": p.name, "x": p.x, "y": p.y, "width": p.width, "height": p.height,
                "sprite": p.sprite.to_string(), "max": p.max, "towards": towards })
        })
        .collect();
    let buttons: Vec<_> = l
        .buttons
        .iter()
        .map(|b| serde_json::json!({ "name": b.name, "x": b.x, "y": b.y, "width": b.width, "height": b.height, "label": b.label }))
        .collect();
    let mut menu = serde_json::json!({
        "id": l.id.to_string(),
        "width": l.width,
        "height": l.height,
        "background": l.background.as_ref().map(ToString::to_string),
        "title": [l.title.0, l.title.1],
        "slots": slots,
        "player_inventory": l.player_inventory.map(|(x, y)| [x, y]),
        "routes": routes,
        "fallback": l.fallback,
        "progress": progress,
        "buttons": buttons,
    });
    if !l.groups.is_empty() {
        menu["groups"] = l.groups.iter().map(|g| serde_json::json!({ "name": g.name, "first": g.first, "count": g.count })).collect();
    }
    menu
}

/// A number as JSON (which has no infinity or NaN; no block setting is either).
fn json_number(v: f32) -> String {
    if v.is_finite() { format!("{v:?}") } else { "0.0".to_owned() }
}

fn json_text(s: &str) -> String {
    let mut out = String::from('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Standard base64 with padding (RFC 4648), as Java's `Base64.getDecoder()` reads it.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { char::from(ABC[(n >> (18 - 6 * i) & 63) as usize]) } else { '=' });
        }
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// A zip of stored (uncompressed) entries, in the map's (sorted) order, every one dated
/// 1980-01-01 00:00 and without extra fields, so equal input gives equal bytes.
fn zip_stored(files: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    const DATE_1980_01_01: u16 = (1 << 5) | 1;
    const UTF8_NAMES: u16 = 1 << 11;
    let u16le = |out: &mut Vec<u8>, v: u16| out.extend_from_slice(&v.to_le_bytes());
    let u32le = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    let len32 = |n: usize| u32::try_from(n).expect("a bundle is far below 4 GiB");

    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let crc = crc.sum();
        let offset = len32(out.len());
        let name_len = u16::try_from(name.len()).expect("asset paths are short");

        u32le(&mut out, 0x0403_4b50);
        for v in [20, UTF8_NAMES, 0, 0, DATE_1980_01_01] {
            u16le(&mut out, v);
        }
        u32le(&mut out, crc);
        u32le(&mut out, len32(data.len()));
        u32le(&mut out, len32(data.len()));
        u16le(&mut out, name_len);
        u16le(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);

        u32le(&mut central, 0x0201_4b50);
        for v in [20, 20, UTF8_NAMES, 0, 0, DATE_1980_01_01] {
            u16le(&mut central, v);
        }
        u32le(&mut central, crc);
        u32le(&mut central, len32(data.len()));
        u32le(&mut central, len32(data.len()));
        for v in [name_len, 0, 0, 0, 0] {
            u16le(&mut central, v);
        }
        u32le(&mut central, 0);
        u32le(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let central_offset = len32(out.len());
    let count = u16::try_from(files.len()).expect("fewer than 65,536 files");
    out.extend_from_slice(&central);
    u32le(&mut out, 0x0605_4b50);
    for v in [0, 0, count, count] {
        u16le(&mut out, v);
    }
    u32le(&mut out, len32(central.len()));
    u32le(&mut out, central_offset);
    u16le(&mut out, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mods::weld_api::ClientEntry;

    fn registered() -> Registered {
        let entry = |kind, path: &'static str, block_item, name: &str| ClientEntry {
            kind,
            id: Identifier::new_static("gems", path),
            copy_of: Identifier::vanilla_static("stone"),
            looks_like: Identifier::vanilla_static("stone"),
            name: name.into(),
            block_item,
            model: None,
            block: (kind == Kind::Block).then_some(crate::mods::weld_api::ClientBlock {
                destroy_time: 1.0,
                explosion_resistance: 6.5,
                friction: 0.6,
                requires_tool: true,
                used: false,
                immovable: false,
                holds_items: false,
            }),
            light: None,
            components: Vec::new(),
            egg_of: None,
            places: None,
            own: None,
        };
        Registered {
            vanilla_blocks: 10,
            vanilla_states: 20,
            vanilla_items: 30,
            client: vec![
                entry(Kind::Block, "ruby_ore", false, "Ruby Ore"),
                entry(Kind::Item, "ruby_ore", true, "Ruby Ore"),
                entry(Kind::Item, "ruby", false, "Ruby \"red\""),
            ],
            ..Registered::default()
        }
    }

    /// The entries of a stored zip, read back by following its central directory.
    fn read_zip(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
        let u16at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]) as usize;
        let u32at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        let end = bytes.len() - 22;
        assert_eq!(u32at(end), 0x0605_4b50);
        let (count, mut at) = (u16at(end + 10), u32at(end + 16));
        let mut out = BTreeMap::new();
        for _ in 0..count {
            assert_eq!(u32at(at), 0x0201_4b50);
            assert_eq!(u16at(at + 10), 0, "stored, not compressed");
            let (size, name_len, local) = (u32at(at + 24), u16at(at + 28), u32at(at + 42));
            let name = String::from_utf8(bytes[at + 46..at + 46 + name_len].to_vec()).unwrap();
            let data_at = local + 30 + u16at(local + 26);
            out.insert(name, bytes[data_at..data_at + size].to_vec());
            at += 46 + name_len;
        }
        out
    }

    #[test]
    fn the_same_content_gives_the_same_bundle() {
        let assets: &[(&str, &[u8])] = &[("assets/gems/textures/item/ruby.png", b"png"), ("assets/gems/models/item/ruby.json", b"{}")];
        let a = build(&registered(), &Patches::new(), assets);
        let mut reversed = assets.to_vec();
        reversed.reverse();
        assert_eq!(a, build(&registered(), &Patches::new(), &reversed), "the order assets are listed in doesn't matter");
        let mut other = registered();
        other.client.swap(1, 2);
        assert_ne!(a.sha256, build(&other, &Patches::new(), assets).sha256, "the registration order is part of the identity");
    }

    /// `ItemBuilder::model`: the bundle writes the item's definition, unless the mod ships its own.
    #[test]
    fn an_item_naming_its_model_gets_a_definition_unless_the_mod_has_one() {
        let mut r = registered();
        let model = Some(Identifier::new_static("gems", "item/shard"));
        r.client.iter_mut().filter(|e| e.kind == Kind::Item && !e.block_item).for_each(|e| e.model.clone_from(&model));
        let files = read_zip(&build(&r, &Patches::new(), &[]).bytes);
        let def: serde_json::Value = serde_json::from_slice(&files["assets/gems/items/ruby.json"]).unwrap();
        assert_eq!(def["model"]["type"], "minecraft:model");
        assert_eq!(def["model"]["model"], "gems:item/shard");
        let own: &[(&str, &[u8])] = &[("assets/gems/items/ruby.json", b"{\"mine\": 1}")];
        assert_eq!(read_zip(&build(&r, &Patches::new(), own).bytes)["assets/gems/items/ruby.json"], b"{\"mine\": 1}", "the mod's own file wins");
    }

    #[test]
    fn it_holds_the_content_list_the_assets_and_a_pack_mcmeta() {
        let b = build(&registered(), &Patches::new(), &[("assets/gems/textures/item/ruby.png", b"png")]);
        let files = read_zip(&b.bytes);
        assert_eq!(
            files.keys().map(String::as_str).collect::<Vec<_>>(),
            ["assets/gems/items/ruby.json", "assets/gems/lang/en_us.json", "assets/gems/models/item/ruby.json", "assets/gems/textures/item/ruby.png", "pack.mcmeta", "weld/content.json"]
        );
        assert_eq!(files["assets/gems/textures/item/ruby.png"], b"png");
        let content: serde_json::Value = serde_json::from_slice(&files["weld/content.json"]).unwrap();
        assert_eq!(content["bundle_format"], 2);
        assert_eq!(content["entries"][2]["id"], "gems:ruby");
        let block = &content["entries"][0]["block"];
        assert_eq!((block["destroy_time"].as_f64(), block["requires_tool"].as_bool()), (Some(1.0), Some(true)));
        assert_eq!(block["explosion_resistance"].as_f64(), Some(6.5));
        assert!(content["entries"][1].get("block").is_none(), "items have no block settings");
        let pack: serde_json::Value = serde_json::from_slice(&files["pack.mcmeta"]).unwrap();
        assert!(pack["pack"]["min_format"][0].as_u64().unwrap() > 0);
    }

    /// Format 5 (client.md 8c): each mod screen's layout, and vanilla's menu type count (bug M1).
    #[test]
    fn menus_are_written_and_raise_the_format() {
        use crate::mods::weld_api::menus::Fill;
        let mut registry = steel_registry::Registry::new_vanilla();
        let mut reg = crate::mods::weld_api::Registrar::new(&mut registry);
        reg.owner = "gems";
        let _ = reg
            .menu("polisher")
            .background("gems:textures/gui/polisher.png")
            .slot("input", 56, 35)
            .accepts_tag("minecraft:coals")
            .slot("output", 116, 35)
            .take_only()
            .player_inventory(8, 84)
            .shift_click_any("player", &["input"], Fill::Forward)
            .shift_click("output", "player", Fill::Backward)
            .inventory_hotbar_fallback()
            .progress("progress", 79, 34, 24, 17, "minecraft:container/furnace/burn_progress")
            .max(60)
            .towards_up()
            .button("polish", 52, 60, 72, 20)
            .label("Polish")
            .register();
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let mut r = registered();
        r.vanilla_menu_types = reg.out.vanilla_menu_types;
        r.menus = std::mem::take(&mut reg.out.menus);
        let b = build(&r, &Patches::new(), &[]);
        let c: serde_json::Value = serde_json::from_slice(&read_zip(&b.bytes)["weld/content.json"]).unwrap();
        assert_eq!((c["bundle_format"].as_u64(), b.format), (Some(5), 5));
        assert_eq!(c["vanilla_menu_types"].as_u64(), Some(r.vanilla_menu_types as u64));
        assert!(r.vanilla_menu_types > 20, "vanilla has its 25 or so menu types");
        let m = &c["menus"][0];
        assert_eq!(m["id"], "gems:polisher");
        assert_eq!((m["width"].as_u64(), m["height"].as_u64()), (Some(176), Some(166)));
        assert_eq!(m["slots"][0], serde_json::json!({ "name": "input", "x": 56, "y": 35, "accepts": "tag", "accepts_id": "minecraft:coals" }));
        assert_eq!(m["slots"][1]["accepts"], "nothing");
        assert_eq!(m["player_inventory"], serde_json::json!([8, 84]));
        assert_eq!(m["routes"][0], serde_json::json!({ "from": "player", "to": ["input"], "fill": "forward" }));
        assert_eq!(m["fallback"], true);
        assert_eq!(m["progress"][0]["towards"], "up");
        assert_eq!(m["progress"][0]["max"], 60);
        assert_eq!(m["buttons"][0]["label"], "Polish");
        let plain: serde_json::Value = serde_json::from_slice(&read_zip(&build(&registered(), &Patches::new(), &[]).bytes)["weld/content.json"]).unwrap();
        assert!(plain.get("menus").is_none() && plain.get("vanilla_menu_types").is_none(), "older formats unchanged");
    }

    /// Format 7 (client.md 8f): each mod's client part as `weld/code/<mod>.wasm`, and a `code` list with what
    /// Weld Client shows the player and the hash its trust is keyed by.
    #[test]
    fn client_code_is_written_and_raises_the_format() {
        let mut r = registered();
        let wasm: &'static [u8] = b"\0asm\x01\0\0\0";
        r.code.push(crate::mods::weld_api::ClientCode {
            owner: "gems",
            name: "Gems",
            version: "1.2.0",
            source: "https://example.com/gems".into(),
            wasm: std::borrow::Cow::Borrowed(wasm),
        });
        let b = build(&r, &Patches::new(), &[]);
        let files = read_zip(&b.bytes);
        assert_eq!(files["weld/code/gems.wasm"], wasm);
        let c: serde_json::Value = serde_json::from_slice(&files["weld/content.json"]).unwrap();
        assert_eq!((c["bundle_format"].as_u64(), b.format), (Some(7), 7));
        assert_eq!(
            c["code"][0],
            serde_json::json!({
                "mod": "gems", "name": "Gems", "version": "1.2.0", "source": "https://example.com/gems",
                "sha256": hex(&Sha256::digest(wasm)), "size": 8
            })
        );
        let plain: serde_json::Value = serde_json::from_slice(&read_zip(&build(&registered(), &Patches::new(), &[]).bytes)["weld/content.json"]).unwrap();
        assert!(plain.get("code").is_none(), "older formats unchanged");
    }

    /// Format 6 (client.md 8d): HUD templates and keys, in payload order; sprites a mod doesn't ship are
    /// caught at start (H4).
    #[test]
    fn huds_and_keys_are_written_and_raise_the_format() {
        use crate::mods::weld_api::hud::Anchor;
        let mut registry = steel_registry::Registry::new_vanilla();
        let mut reg = crate::mods::weld_api::Registrar::new(&mut registry);
        reg.owner = "gems";
        let _ = reg.hud("polish_bar").bar("gems:hud/polish_bar").at(Anchor::TopCenter, 0, 20).register();
        let _ = reg.hud("note").text(64).at(Anchor::BottomCenter, 0, -60).register();
        let _ = reg.hud("heart").icon("minecraft:hud/heart/full").register();
        let _ = reg.key("show_time").name("Show polishing time").default_key("key.keyboard.k").register();
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let mut r = registered();
        r.huds = std::mem::take(&mut reg.out.huds);
        r.keys = std::mem::take(&mut reg.out.keys);
        let b = build(&r, &Patches::new(), &[]);
        let c: serde_json::Value = serde_json::from_slice(&read_zip(&b.bytes)["weld/content.json"]).unwrap();
        assert_eq!((c["bundle_format"].as_u64(), b.format), (Some(6), 6));
        assert_eq!(c["hud"][0], serde_json::json!({ "id": "gems:polish_bar", "kind": "bar", "sprite": "gems:hud/polish_bar", "anchor": "top_center", "x": 0, "y": 20 }));
        assert_eq!(c["hud"][1], serde_json::json!({ "id": "gems:note", "kind": "text", "max_chars": 64, "anchor": "bottom_center", "x": 0, "y": -60 }));
        assert_eq!(c["hud"][2]["anchor"], "top_left");
        assert_eq!(c["keys"], serde_json::json!([{ "id": "gems:show_time", "name": "Show polishing time", "default": "key.keyboard.k", "category": "Gems" }]));

        let missing = missing_sprites(&r, &[]);
        assert_eq!(missing, ["hud \"gems:polish_bar\": its sprite gems:hud/polish_bar has no assets/gems/textures/gui/sprites/hud/polish_bar.png"], "vanilla's sprites aren't checked");
        assert!(missing_sprites(&r, &["assets/gems/textures/gui/sprites/hud/polish_bar.png"]).is_empty());
        let plain: serde_json::Value = serde_json::from_slice(&read_zip(&build(&registered(), &Patches::new(), &[]).bytes)["weld/content.json"]).unwrap();
        assert!(plain.get("hud").is_none() && plain.get("keys").is_none(), "older formats unchanged");
    }

    /// Format 4 (client.md 8b): each mod's creative tab; without tabs the content list is as before.
    #[test]
    fn tabs_are_written_and_raise_the_format() {
        let mut r = registered();
        let plain: serde_json::Value = serde_json::from_slice(&read_zip(&build(&r, &Patches::new(), &[]).bytes)["weld/content.json"]).unwrap();
        assert!(plain.get("tabs").is_none());
        r.tabs.push(crate::mods::weld_api::Tab {
            owner: "gems",
            icon: Identifier::new_static("gems", "ruby"),
            name: "Gems \"red\"".into(),
            items: vec![Identifier::new_static("gems", "ruby_ore"), Identifier::new_static("gems", "ruby")],
        });
        let b = build(&r, &Patches::new(), &[]);
        let c: serde_json::Value = serde_json::from_slice(&read_zip(&b.bytes)["weld/content.json"]).unwrap();
        assert_eq!((c["bundle_format"].as_u64(), b.format), (Some(4), 4));
        assert_eq!(c["tabs"], serde_json::json!([{ "mod": "gems", "icon": "gems:ruby", "name": "Gems \"red\"", "items": ["gems:ruby_ore", "gems:ruby"] }]));
    }

    /// Format 3 (client.md 8a): only a server whose content uses item settings or light sends it.
    #[test]
    fn settings_and_light_are_written_and_raise_the_format() {
        let content = |r: &Registered, p: &Patches| -> serde_json::Value {
            serde_json::from_slice(&read_zip(&build(r, p, &[]).bytes)["weld/content.json"]).unwrap()
        };
        let mut r = registered();
        assert_eq!((content(&r, &Patches::new())["bundle_format"].as_u64(), build(&r, &Patches::new(), &[]).format), (Some(2), 2), "no settings: format 2, as before");
        let keys = ["max_stack_size", "food", "damage"].map(Identifier::vanilla_static);
        r.client[1].components = keys.to_vec();
        let patch = vec![(keys[0].clone(), Some(vec![16])), (keys[1].clone(), Some(vec![0xFB, 0xFF, 0x10])), (keys[2].clone(), None)];
        let patches = Patches::from([(r.client[1].id.clone(), patch)]);
        r.client[0].light = Some(crate::mods::weld_api::settings::Light { base: 0, when: vec![("lit".into(), "true".into(), 15)] });
        let c = content(&r, &patches);
        assert_eq!((c["bundle_format"].as_u64(), build(&r, &patches, &[]).format), (Some(3), 3));
        let item = &c["entries"][1]["components"];
        assert_eq!(item["minecraft:max_stack_size"], "EA==");
        assert_eq!(item["minecraft:food"], "+/8Q");
        assert!(item["minecraft:damage"].is_null(), "a removed component is null");
        assert_eq!(c["entries"][0]["light"], serde_json::json!({ "base": 0, "when": [["lit", "true", 15]] }));
        assert!(c["entries"][2].get("components").is_none() && c["entries"][2].get("light").is_none());
    }

    /// Format 10: slot groups, and a block whose item holds its items, whose screen then refuses shulker boxes.
    #[test]
    fn groups_and_holding_blocks_are_written_and_raise_the_format() {
        let content = |r: &Registered| -> serde_json::Value { serde_json::from_slice(&read_zip(&build(r, &Patches::new(), &[]).bytes)["weld/content.json"]).unwrap() };
        let mut registry = steel_registry::Registry::new_vanilla();
        let mut reg = crate::mods::weld_api::Registrar::new(&mut registry);
        reg.owner = "gems";
        let plain = reg.menu("plain").slot("a", 8, 18).register();
        let grid = reg.menu("grid").slot("a", 8, 18).slots("items", 8, 40, 9, 2).register();
        let c = content(&reg.out);
        assert_eq!(c["bundle_format"], 10, "a grid");
        assert!(c["menus"][0].get("groups").is_none() && c["menus"][0].get("no_containers").is_none(), "as before");
        assert_eq!(c["menus"][1]["groups"], serde_json::json!([{ "name": "items", "first": 1, "count": 18 }]));
        assert_eq!(c["menus"][1]["slots"][18]["name"], "items.17");
        let _ = reg.block("shelf").copy_of("minecraft:stone").drops(crate::mods::weld_api::loot::Loot::nothing()).keeps(plain).register();
        let _ = reg.block("crate").copy_of("minecraft:stone").drops(crate::mods::weld_api::loot::Loot::nothing()).keeps(grid).keeps_items_when_broken().register();
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let c = content(&reg.out);
        assert!(c["menus"][0].get("no_containers").is_none() && c["entries"][0]["block"].get("holds_items").is_none());
        assert_eq!((c["menus"][1]["no_containers"].as_bool(), c["entries"][1]["block"]["holds_items"].as_bool()), (Some(true), Some(true)));
    }

    /// Format 11: what a block shows, and the number of the block entity type that carries it.
    #[test]
    fn shown_items_are_written_and_raise_the_format() {
        let content = |r: &Registered| -> serde_json::Value { serde_json::from_slice(&read_zip(&build(r, &Patches::new(), &[]).bytes)["weld/content.json"]).unwrap() };
        let mut registry = steel_registry::Registry::new_vanilla();
        let mut reg = crate::mods::weld_api::Registrar::new(&mut registry);
        reg.owner = "gems";
        let nothing = crate::mods::weld_api::loot::Loot::nothing;
        let _ = reg.block("shelf").copy_of("minecraft:stone").drops(nothing()).slot("a").register();
        let c = content(&reg.out);
        assert!(c.get("vanilla_block_entity_types").is_none() && c["entries"][0]["block"].get("shows").is_none(), "as before");
        let _ = reg.block("board").copy_of("minecraft:stone").drops(nothing()).slot("a").slots("b", 2).shows("b.1", 0.25, 1.0, 0.5).size(0.75).flat().shows("a", 0.5, 1.5, 0.5).spins().register();
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let c = content(&reg.out);
        assert_eq!((c["bundle_format"].as_u64(), c["vanilla_block_entity_types"].as_u64()), (Some(11), Some(reg.out.vanilla_block_entity_types as u64)));
        assert!(reg.out.vanilla_block_entity_types > 40);
        assert_eq!(
            c["entries"][1]["block"]["shows"],
            serde_json::json!([
                { "x": 0.25, "y": 1.0, "z": 0.5, "size": 0.75, "flat": true, "spins": false },
                { "x": 0.5, "y": 1.5, "z": 0.5, "size": 0.5, "flat": false, "spins": true },
            ])
        );
    }

    /// Format 8: a block with `on_used` is marked, so Weld Client takes the click instead of predicting a placement.
    #[test]
    fn a_used_block_is_marked_and_raises_the_format() {
        let mut r = registered();
        let content = |r: &Registered| -> serde_json::Value { serde_json::from_slice(&read_zip(&build(r, &Patches::new(), &[]).bytes)["weld/content.json"]).unwrap() };
        assert!(content(&r)["entries"][0]["block"].get("used").is_none(), "unmarked: as before");
        r.client[0].block.as_mut().unwrap().used = true;
        let c = content(&r);
        assert_eq!((c["bundle_format"].as_u64(), c["entries"][0]["block"]["used"].as_bool()), (Some(8), Some(true)));
    }

    #[test]
    fn base64_is_rfc_4648() {
        assert_eq!([base64(b""), base64(b"f"), base64(b"fo"), base64(b"foo"), base64(b"foob")], ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYg=="]);
    }

    #[test]
    fn names_are_filled_in_only_where_a_mod_has_none() {
        let files = read_zip(&build(&registered(), &Patches::new(), &[]).bytes);
        let lang: serde_json::Value = serde_json::from_slice(&files["assets/gems/lang/en_us.json"]).unwrap();
        assert_eq!(lang["block.gems.ruby_ore"], "Ruby Ore");
        assert_eq!(lang["item.gems.ruby"], "Ruby \"red\"");
        assert!(lang.get("item.gems.ruby_ore").is_none(), "a block item uses its block's name");

        let own: &[(&str, &[u8])] = &[("assets/gems/lang/en_us.json", b"{\"item.gems.ruby\": \"Rubin\"}")];
        let files = read_zip(&build(&registered(), &Patches::new(), own).bytes);
        assert_eq!(files["assets/gems/lang/en_us.json"], own[0].1, "the mod's own file is kept");
    }
}
