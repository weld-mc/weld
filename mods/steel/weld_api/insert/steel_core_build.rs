//! Weld API, in steel-core's build script: `vanilla_behavior()` for modded blocks (design, wasm.md §4).
//!
//! SteelMC's build script generates one statement per vanilla block,
//! `registry.set_behavior(&vanilla_blocks::X, Box::new(Class::new(&vanilla_blocks::X, args…)))`. From the
//! same statements this adds `weld_vanilla_behavior(source, block)`: the behaviour of `source` (a vanilla
//! block), built for `block` (the modded copy), so every vanilla class gets its own arguments for free and
//! follows SteelMC's updates. It works on the generated text (`quote`'s spacing); if that ever changes
//! shape, the build stops here with a message instead of silently leaving blocks out.
//!
//! It also adds `weld_partly_vanilla(source)`: why a copy of `source` would behave only partly as `source`
//! (design §4, "partly vanilla"), for the warning at registration. Found three ways:
//! - its constructor gets other vanilla blocks (a pumpkin stem grows vanilla pumpkins);
//! - it's in a table keyed by vanilla blocks (`build/weathering.json`: copied copper doesn't weather);
//! - SteelMC's code names it (`vanilla_blocks::SCAFFOLDING` in the scaffolding class: a copy doesn't support
//!   itself). Tests, worldgen (which only places blocks) and the generated code are left out.
//!
//! And `weld_kind(name)`: vanilla's class of a block and of its item, from SteelMC's list of them (`build/classes.json`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const START: &str = "registry . set_behavior (& vanilla_blocks :: ";
const BOX: &str = " , Box :: new (";
const END: &str = ") ,) ;";

/// Hook (`after` the `blocks::build` call in `main`): appends `weld_vanilla_behavior` to the generated code.
pub fn add_vanilla_behavior(code: &mut String) {
    let mut arms = String::new();
    let mut count = 0;
    let mut why: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut rest = code.as_str();
    while let Some(at) = rest.find(START) {
        let stmt = &rest[at + START.len()..];
        let (block, after) = stmt.split_once(BOX).unwrap_or_else(|| unexpected(stmt));
        let end = after.find(END).unwrap_or_else(|| unexpected(stmt));
        let constructor = &after[..end];
        // `Class :: new (& vanilla_blocks :: X` then `)` or ` , more args`: the first argument becomes `block`.
        let own = format!(":: new (& vanilla_blocks :: {block}");
        let Some(at) = constructor.find(&own) else { unexpected(stmt) };
        let args = &constructor[at + own.len()..];
        if !(args.starts_with(')') || args.starts_with(" ,")) || !block.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            unexpected(stmt);
        }
        let others: BTreeSet<String> = args
            .split("vanilla_blocks :: ")
            .skip(1)
            .map(|t| t.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>().to_lowercase())
            .collect();
        if !others.is_empty() {
            let list: Vec<_> = others.into_iter().collect();
            why.entry(block.to_owned()).or_default().push(format!("it's built with other vanilla blocks ({})", list.join(", ")));
        }
        let constructor = format!("{}:: new (block{args}", &constructor[..at]);
        arms.push_str(&format!(
            "if ::core::ptr::eq(source, &vanilla_blocks::{block}) {{ return Some(Box::new({constructor})); }}\n"
        ));
        count += 1;
        rest = &after[end..];
    }
    assert!(count > 0, "Weld (weld_api): found no `set_behavior` statements in the generated block behaviours");
    partly_vanilla_from_sources(&mut why);
    let mut partly = String::new();
    for (block, reasons) in &why {
        // only blocks with a behaviour of their own can be asked for with `vanilla_behavior()`
        if arms.contains(&format!("&vanilla_blocks::{block})")) {
            let text = reasons.join("; ").replace('\\', "/").replace('"', "'");
            partly.push_str(&format!("if ::core::ptr::eq(source, &vanilla_blocks::{block}) {{ return Some(\"{text}\"); }}\n"));
        }
    }
    code.push_str(&format!(
        "\n/// Added by Weld (weld_api): the behaviour of vanilla block `source`, built for `block` (its modded \
         copy); `None` for plain blocks.\n\
         pub fn weld_vanilla_behavior(source: steel_registry::blocks::BlockRef, block: steel_registry::blocks::BlockRef) \
         -> Option<Box<dyn crate::behavior::BlockBehavior>> {{\n{arms}None\n}}\n\
         \n/// Added by Weld (weld_api): why a copy of `source` with `vanilla_behavior()` acts only partly as it.\n\
         pub fn weld_partly_vanilla(source: steel_registry::blocks::BlockRef) -> Option<&'static str> {{\n{partly}None\n}}\n"
    ));
    code.push_str(&kinds());
}

/// `weld_kind`, from `build/classes.json`.
fn kinds() -> String {
    let text = std::fs::read_to_string("build/classes.json").expect("Weld (weld_api): SteelMC's build/classes.json can't be read");
    let classes: serde_json::Value = serde_json::from_str(&text).expect("Weld (weld_api): SteelMC's build/classes.json isn't JSON");
    let text = |entry: &serde_json::Value, key: &str| entry[key].as_str().unwrap_or("").to_owned();
    let list = |name: &str| classes[name].as_array().cloned().unwrap_or_else(|| panic!("Weld (weld_api): build/classes.json has no {name}"));
    let items: BTreeMap<String, String> = list("items").iter().map(|i| (text(i, "block"), text(i, "class"))).collect();
    let mut arms: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for block in list("blocks") {
        let name = text(&block, "name");
        let item = items.get(&name).cloned().unwrap_or_default();
        arms.entry((text(&block, "class"), item)).or_default().push(format!("\"{name}\""));
    }
    let arms: String = arms.iter().map(|((block, item), names)| format!("{} => (\"{block}\", \"{item}\"),\n", names.join(" | "))).collect();
    format!(
        "\n/// Added by Weld (weld_api): vanilla's class of a vanilla block and of its item, empty where there's none.\n\
         pub fn weld_kind(name: &str) -> (&'static str, &'static str) {{\nmatch name {{\n{arms}_ => (\"\", \"\"),\n}}\n}}\n"
    )
}

/// The tables and code that name vanilla blocks (see the module's docs). Runs in the build script, whose
/// working folder is steel-core's.
fn partly_vanilla_from_sources(why: &mut BTreeMap<String, Vec<String>>) {
    for table in ["weathering", "waxables", "candle_cakes", "skull_types"] {
        // A table SteelMC drops or renames only means fewer warnings, so a missing one is skipped.
        let Ok(text) = std::fs::read_to_string(format!("build/{table}.json")) else { continue };
        let names: BTreeSet<&str> = text.split('"').skip(1).step_by(2).collect();
        for name in names {
            if name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
                why.entry(name.to_uppercase()).or_default().push(format!("it's in SteelMC's {table} table"));
            }
        }
    }
    let mut named: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    scan(Path::new("src"), &mut named);
    for (block, files) in named {
        let shown: Vec<_> = files.iter().take(3).cloned().collect();
        let more = if files.len() > 3 { format!(" and {} more", files.len() - 3) } else { String::new() };
        why.entry(block).or_default().push(format!("SteelMC's code names it ({}{more})", shown.join(", ")));
    }
}

fn scan(dir: &Path, named: &mut BTreeMap<String, BTreeSet<String>>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let shown = path.strip_prefix("src").unwrap_or(&path).to_string_lossy().replace('\\', "/");
        let left_out = ["generated", "mods", "worldgen", "test", "fixture"].iter().any(|w| shown.split('/').any(|part| part.contains(w)));
        if left_out {
            continue;
        }
        if path.is_dir() {
            scan(&path, named);
        } else if shown.ends_with(".rs") {
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let code = text.split("#[cfg(test)]").next().unwrap_or("");
            for part in code.split("vanilla_blocks::").skip(1) {
                let name: String = part.chars().take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_').collect();
                if !name.is_empty() {
                    named.entry(name).or_default().insert(shown.clone());
                }
            }
        }
    }
}

fn unexpected(stmt: &str) -> ! {
    let shown: String = stmt.chars().take(200).collect();
    panic!("Weld (weld_api): SteelMC's generated block behaviours changed shape, near `{shown}`; update insert/steel_core_build.rs")
}

/// The folders of vanilla's data that `weld_api` reads (api.md 9a): the tags, for the tag graph, and the
/// predicates loot tables name (`minecraft:tool/can_silk_touch`), the loot tables that aren't a block's (9h-2), the structures, for
/// which tag their biomes come from (9h-3), and the biomes, dimension types and the day, for what a mod's copies (9j).
const VANILLA_FOLDERS: &[&str] = &["tags", "predicate", "loot_table", "worldgen/structure", "worldgen/biome", "dimension_type", "timeline"];

/// Hook (`after` the `loot_tables::build` call in `main`): writes `weld_vanilla_data.rs` to `OUT_DIR`, vanilla's
/// data files as `("data/minecraft/...", include_bytes!(...))`, sorted by path, for `weld_api::data`. Done here,
/// not by the weave: SteelMC extracts these files from the server jar in steel-utils' build script (a build
/// dependency of steel-core, so it has run by now), and a fresh checkout doesn't have them before that.
pub fn write_vanilla_data<T>(_: &mut T) {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let root = Path::new(&manifest).join("../steel-utils/build_assets/builtin_datapacks/minecraft");
    let mut files = Vec::new();
    for folder in VANILLA_FOLDERS {
        let dir = root.join(folder);
        println!("cargo:rerun-if-changed={}", dir.display());
        walk(&dir, &mut files);
    }
    files.retain(|p| !p.starts_with(root.join("loot_table/blocks")));
    let mut entries: Vec<(String, String)> = files
        .iter()
        .map(|p| {
            let inner = p.strip_prefix(&root).expect("under the root").components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            let full = std::fs::canonicalize(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            (format!("data/minecraft/{inner}"), full.to_string_lossy().trim_start_matches(r"\\?\").to_owned())
        })
        .collect();
    entries.sort();
    assert!(!entries.is_empty(), "Weld API: no vanilla data files in {} (SteelMC's extraction moved?)", root.display());
    let mut s = String::from("&[\n");
    for (path, full) in entries {
        s += &format!("    ({path:?}, include_bytes!({full:?})),\n");
    }
    s += "]\n";
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    std::fs::write(Path::new(&out).join("weld_vanilla_data.rs"), s).expect("writing weld_vanilla_data.rs");
}

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("Weld API: {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("a folder entry").path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|e| e == "json") {
            out.push(path);
        }
    }
}
