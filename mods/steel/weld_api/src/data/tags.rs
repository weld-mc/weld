//! The tag graph (api.md 9a): each tag's **sources** (values and `#` includes), from vanilla's tag files, the
//! server's own lists, mods' tag files and mods' calls (`block_tag`, `item_tag`, `mined_with`), resolved into the
//! flat lists SteelMC keeps. A tag written is then also in every tag that includes it (bug D1: a block added to
//! `minecraft:logs_that_burn` is in `minecraft:logs`; a mod's ore in `c:ores/ruby` is in `c:ores` when that
//! includes `#c:ores/ruby`).
//!
//! Nothing else writes tags: the registrar resolves the graph before the late pass (which reads tags) and again
//! after it (which may add to them), and only then checks that the tags mods named exist.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

use serde_json::Value;
use steel_registry::{Registry, RegistryEntry, RegistryExt, TaggedRegistryExt};
use steel_utils::Identifier;

use super::conditions;

/// A registry's tags, as the graph needs them.
pub(crate) trait Tags {
    /// Whether the registry holds this entry.
    fn has(&self, id: &Identifier) -> bool;
    /// The tags it has.
    fn tag_names(&self) -> Vec<String>;
    /// A tag's entries, if it has the tag.
    fn list(&self, tag: &Identifier) -> Option<Vec<String>>;
    fn write(&mut self, tag: &Identifier, entries: Vec<Identifier>);
}

impl<T: TaggedRegistryExt> Tags for T {
    fn has(&self, id: &Identifier) -> bool {
        RegistryExt::by_key(self, id).is_some()
    }

    fn tag_names(&self) -> Vec<String> {
        self.tag_keys().map(ToString::to_string).collect()
    }

    fn list(&self, tag: &Identifier) -> Option<Vec<String>> {
        self.get_tag(tag).map(|v| v.iter().map(|e| RegistryEntry::key(*e).to_string()).collect())
    }

    fn write(&mut self, tag: &Identifier, entries: Vec<Identifier>) {
        self.modify_tag(tag, |_| entries);
    }
}

macro_rules! tag_registries {
    ($($folder:literal => $field:ident),* $(,)?) => {
        /// The tag folders Weld reads, one per registry SteelMC keeps tags for (vanilla's folder names).
        pub(crate) const FOLDERS: &[&str] = &[$($folder),*];

        /// A tag folder's registry.
        pub(crate) fn tags_of<'r>(registry: &'r Registry, folder: &str) -> Option<&'r dyn Tags> {
            match folder {
                $($folder => Some(&registry.$field),)*
                _ => None,
            }
        }

        fn tags_of_mut<'r>(registry: &'r mut Registry, folder: &str) -> Option<&'r mut dyn Tags> {
            match folder {
                $($folder => Some(&mut registry.$field),)*
                _ => None,
            }
        }
    };
}

tag_registries! {
    "attribute" => attributes,
    "banner_pattern" => banner_patterns,
    "block" => blocks,
    "damage_type" => damage_types,
    "dialog" => dialogs,
    "enchantment" => enchantments,
    "entity_type" => entity_types,
    "fluid" => fluids,
    "instrument" => instruments,
    "item" => items,
    "jukebox_song" => jukebox_songs,
    "mob_effect" => mob_effects,
    "painting_variant" => painting_variants,
    "point_of_interest_type" => poi_types,
    "potion" => potions,
    "timeline" => timelines,
    "trim_material" => trim_materials,
    "trim_pattern" => trim_patterns,
    "villager_type" => villager_types,
    "world_clock" => world_clocks,
    "worldgen/biome" => biomes,
    "worldgen/structure" => structures,
}

/// Who put values in a tag: vanilla's files, the server's own list, or a mod.
const VANILLA: &str = "minecraft";
const SERVER: &str = "the server";

/// One file's or call's contribution to a tag.
#[derive(Clone, Debug)]
pub(crate) struct Source {
    pub owner: &'static str,
    /// The data file, or `None` for a call (`block_tag`, ...).
    pub file: Option<String>,
    /// `"replace": true`: drops the sources before it.
    pub replace: bool,
    pub values: Vec<Entry>,
}

/// A tag value: an id or an include (`#tag`), required unless the file says otherwise.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub id: String,
    pub include: bool,
    pub required: bool,
}

impl Entry {
    pub(crate) fn id(id: &Identifier) -> Self {
        Self { id: id.to_string(), include: false, required: true }
    }
}

impl Source {
    /// What a call adds: one entry.
    pub(crate) fn call(owner: &'static str, entry: &Identifier) -> Self {
        Self { owner, file: None, replace: false, values: vec![Entry::id(entry)] }
    }

    fn whose(&self) -> String {
        match &self.file {
            Some(f) => format!("mod `{}`: {f}", self.owner),
            None => format!("mod `{}`", self.owner),
        }
    }
}

/// A tag a mod named, which must exist once the graph is resolved: `(folder, tag, the error if it doesn't)`.
struct Need {
    folder: &'static str,
    tag: String,
    error: String,
}

/// The mods' sources, and the tags they named (the base, vanilla's and the server's, is added at resolve time).
#[derive(Default)]
pub(crate) struct Graph {
    added: Vec<(&'static str, String, Source)>,
    needs: Vec<Need>,
}

impl Graph {
    pub(crate) fn add(&mut self, folder: &'static str, tag: String, source: Source) {
        self.added.push((folder, tag, source));
    }

    /// A tag a mod's call names: it must exist after the graph is resolved (a mod's own file may create it).
    pub(crate) fn need(&mut self, folder: &'static str, tag: String, error: String) {
        self.needs.push(Need { folder, tag, error });
    }

    /// Resolves every folder a mod added to and writes the tags whose entries changed. `last`: the final pass,
    /// which reports mistakes (a pass before it would report them twice, or too early: before the late pass).
    pub(crate) fn resolve(&self, registry: &mut Registry, last: bool, errors: &mut Vec<String>) {
        if last {
            errors.extend(vanilla().1.iter().cloned());
        }
        for &folder in FOLDERS {
            if !self.added.iter().any(|(f, _, _)| *f == folder) {
                continue;
            }
            let tags = tags_of_mut(registry, folder).expect("every folder has its registry");
            let resolved = self.resolve_folder(folder, &*tags, last, errors);
            for (tag, entries) in resolved {
                let id: Identifier = tag.parse().expect("tag names were checked when read");
                let now: HashSet<String> = tags.list(&id).unwrap_or_default().into_iter().collect();
                if tags.list(&id).is_none() || now != entries.iter().cloned().collect::<HashSet<_>>() {
                    tags.write(&id, entries.iter().map(|e| e.parse().expect("entries were checked")).collect());
                }
            }
        }
        if last {
            for n in &self.needs {
                let exists = tags_of(registry, n.folder).is_some_and(|t| t.tag_names().contains(&n.tag));
                if !exists {
                    errors.push(n.error.clone());
                }
            }
        }
    }

    /// Every tag of one folder, resolved: `tag → entries` (each once, in the order first met).
    pub(crate) fn resolve_folder(&self, folder: &'static str, tags: &dyn Tags, last: bool, errors: &mut Vec<String>) -> BTreeMap<String, Vec<String>> {
        let mut sources: BTreeMap<String, Vec<Source>> = BTreeMap::new();
        for (f, tag, s) in &vanilla().0 {
            if *f == folder {
                sources.entry(tag.clone()).or_default().push(s.clone());
            }
        }
        // The server's own tags without a vanilla file (Fabric's conventional `c:` tags): their lists as they are.
        for tag in tags.tag_names() {
            if !sources.contains_key(&tag) {
                let id: Identifier = tag.parse().expect("the server's tag names parse");
                let values = tags.list(&id).unwrap_or_default().into_iter().map(|e| Entry { id: e, include: false, required: true }).collect();
                sources.insert(tag, vec![Source { owner: SERVER, file: None, replace: false, values }]);
            }
        }
        for (f, tag, s) in &self.added {
            if *f != folder {
                continue;
            }
            let list = sources.entry(tag.clone()).or_default();
            if s.replace {
                let others: Vec<String> = list.iter().filter(|o| o.owner != s.owner && !o.values.is_empty()).map(|o| o.owner.to_owned()).collect();
                if last && !others.is_empty() {
                    log::warn!("[Weld API] {}: \"replace\": true drops what {} put in tag {tag}", s.whose(), others.join(", "));
                }
                list.clear();
            }
            list.push(s.clone());
        }
        let mut walk = Walk { folder, sources: &sources, tags, last, errors, done: HashMap::new(), path: Vec::new() };
        // A tag exists if vanilla, the server or a data file has it: a call alone doesn't make one (a typo in
        // `block_tag` is an error, not a new tag).
        let exists = |list: &[Source]| list.iter().any(|s| s.owner == VANILLA || s.owner == SERVER || s.file.is_some());
        sources.iter().filter(|(_, l)| exists(l)).map(|(t, _)| (t.clone(), walk.tag(t))).collect()
    }
}

/// Resolving one folder: depth first over includes, with a cycle check.
struct Walk<'s> {
    folder: &'static str,
    sources: &'s BTreeMap<String, Vec<Source>>,
    tags: &'s dyn Tags,
    last: bool,
    errors: &'s mut Vec<String>,
    done: HashMap<String, Vec<String>>,
    /// The tags being resolved, outermost first.
    path: Vec<String>,
}

impl Walk<'_> {
    fn tag(&mut self, tag: &str) -> Vec<String> {
        if let Some(d) = self.done.get(tag) {
            return d.clone();
        }
        if let Some(at) = self.path.iter().position(|t| t == tag) {
            if self.last {
                let cycle = self.path[at..].iter().chain(std::iter::once(&tag.to_owned())).map(|t| format!("#{t}")).collect::<Vec<_>>();
                self.errors.push(format!("{} tags include each other: {}", self.folder, cycle.join(" → ")));
            }
            return Vec::new();
        }
        self.path.push(tag.to_owned());
        let mut out: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for s in self.sources.get(tag).into_iter().flatten() {
            // Vanilla's and the server's own entries may name what SteelMC doesn't have: skipped quietly.
            let base = s.owner == VANILLA || s.owner == SERVER;
            for v in &s.values {
                if v.include {
                    if self.sources.contains_key(&v.id) {
                        for e in self.tag(&v.id) {
                            if seen.insert(e.clone()) {
                                out.push(e);
                            }
                        }
                    } else if v.required && !base && self.last {
                        self.errors.push(format!("{}: tag {tag} includes #{}, which is not a {} tag", s.whose(), v.id, self.folder));
                    }
                } else if v.id.parse::<Identifier>().is_ok_and(|id| self.tags.has(&id)) {
                    if seen.insert(v.id.clone()) {
                        out.push(v.id.clone());
                    }
                } else if v.required && !base && self.last {
                    self.errors.push(format!("{}: tag {tag}: \"{}\" is not in the {} registry", s.whose(), v.id, self.folder));
                }
            }
        }
        self.path.pop();
        self.done.insert(tag.to_owned(), out.clone());
        out
    }
}

/// Vanilla's data files, extracted by SteelMC's build from the server jar and listed by weld_api's build-script
/// insert (`write_vanilla_data`): `(data/minecraft/... path, bytes)`.
pub(crate) const VANILLA_DATA: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/weld_vanilla_data.rs"));

/// Vanilla's tag files (`VANILLA_DATA`), read once: `(folder, tag, source)`, and any
/// mistakes reading them (reported at the first final resolve).
fn vanilla() -> &'static (Vec<(&'static str, String, Source)>, Vec<String>) {
    static VANILLA_TAGS: OnceLock<(Vec<(&'static str, String, Source)>, Vec<String>)> = OnceLock::new();
    VANILLA_TAGS.get_or_init(|| {
        let mut out = Vec::new();
        let mut errors = Vec::new();
        for (path, bytes) in VANILLA_DATA {
            // Vanilla's tags for registries SteelMC keeps no tags for (`game_event`, `villager_trade`, ...): not ours.
            let read = match super::classify(path) {
                Ok(super::Kind::Tag { folder, tag }) => read_file(VANILLA, path, bytes, None).map(|s| s.map(|s| (folder, tag, s))),
                _ => continue,
            };
            match read {
                Ok(Some(t)) => out.push(t),
                Ok(None) => {}
                Err(e) => errors.push(format!("vanilla's {path}: {e}")),
            }
        }
        (out, errors)
    })
}

/// Reads a tag file: `{"replace": bool, "values": [...]}` plus load conditions. `None`: its conditions aren't
/// met (vanilla's files have none: `ctx` is `None` for them).
pub(crate) fn read_file(owner: &'static str, path: &str, bytes: &[u8], ctx: Option<&mut conditions::Ctx<'_>>) -> Result<Option<Source>, String> {
    let json: Value = serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
    let Value::Object(file) = json else { return Err("a tag file must be a JSON object".into()) };
    if let Some(key) = file.keys().find(|k| !matches!(k.as_str(), "replace" | "values") && !conditions::KEYS.contains(&k.as_str())) {
        return Err(format!("unknown field \"{key}\" (a tag file has \"values\" and \"replace\")"));
    }
    if let Some(ctx) = ctx
        && !conditions::met(&file, ctx)
    {
        return Ok(None);
    }
    let replace = match file.get("replace") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("\"replace\" must be true or false".into()),
    };
    let Some(Value::Array(list)) = file.get("values") else { return Err("it has no \"values\" list".into()) };
    let mut values = Vec::with_capacity(list.len());
    for (i, v) in list.iter().enumerate() {
        let (text, required) = match v {
            Value::String(s) => (s.as_str(), true),
            Value::Object(o) => {
                if let Some(key) = o.keys().find(|k| !matches!(k.as_str(), "id" | "required")) {
                    return Err(format!("values[{i}]: unknown field \"{key}\" (an entry has \"id\" and \"required\")"));
                }
                let Some(Value::String(id)) = o.get("id") else { return Err(format!("values[{i}]: it has no \"id\"")) };
                let required = match o.get("required") {
                    None => true,
                    Some(Value::Bool(b)) => *b,
                    Some(_) => return Err(format!("values[{i}]: \"required\" must be true or false")),
                };
                (id.as_str(), required)
            }
            _ => return Err(format!("values[{i}]: must be an id, \"#tag\" or {{\"id\": ..., \"required\": ...}}")),
        };
        let (include, raw) = text.strip_prefix('#').map_or((false, text), |t| (true, t));
        let id: Identifier = raw.parse().map_err(|e| format!("values[{i}]: \"{text}\": {e}"))?;
        values.push(Entry { id: id.to_string(), include, required });
    }
    Ok(Some(Source { owner, file: Some(path.to_owned()), replace, values }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(owner: &'static str, values: &[&str]) -> Source {
        let values = values
            .iter()
            .map(|v| {
                let (include, id) = v.strip_prefix('#').map_or((false, *v), |t| (true, t));
                let (id, required) = id.strip_suffix('?').map_or((id, true), |i| (i, false));
                Entry { id: id.parse::<Identifier>().unwrap().to_string(), include, required }
            })
            .collect();
        Source { owner, file: Some(format!("data/{owner}/tags/x.json")), replace: false, values }
    }

    /// The no-change check (bug D2): with no mod's sources, resolving vanilla's files gives every tag exactly
    /// SteelMC's built-in entries, in every registry.
    #[test]
    fn vanilla_files_resolve_to_the_servers_own_tags() {
        crate::bootstrap::init_globals();
        let registry = Registry::new_vanilla();
        assert!(vanilla().1.is_empty(), "{:?}", vanilla().1);
        assert!(vanilla().0.len() > 800, "vanilla's tag files are embedded ({})", vanilla().0.len());
        let graph = Graph::default();
        let mut differ = Vec::new();
        let mut checked = 0;
        for &folder in FOLDERS {
            let tags = tags_of(&registry, folder).unwrap();
            let mut errors = Vec::new();
            for (tag, entries) in graph.resolve_folder(folder, tags, true, &mut errors) {
                let id: Identifier = tag.parse().unwrap();
                let server: HashSet<String> = tags.list(&id).unwrap_or_default().into_iter().collect();
                let ours: HashSet<String> = entries.into_iter().collect();
                checked += 1;
                if server != ours {
                    differ.push(format!("{folder} {tag}: only the server's {:?}, only ours {:?}", server.difference(&ours).collect::<Vec<_>>(), ours.difference(&server).collect::<Vec<_>>()));
                }
            }
            assert!(errors.is_empty(), "{errors:?}");
        }
        assert!(checked > 1000, "{checked} tags checked");
        assert!(differ.is_empty(), "{} differ:\n{}", differ.len(), differ.join("\n"));
    }

    /// Bug D1: a value added to a tag reaches every tag that includes it.
    #[test]
    fn an_entry_reaches_the_tags_that_include_its_tag() {
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut graph = Graph::default();
        graph.add("block", "minecraft:logs_that_burn".into(), source("gems", &["minecraft:stone"]));
        let mut errors = Vec::new();
        graph.resolve(&mut registry, true, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        let has = |tag: &str| registry.blocks.is_in_tag(&steel_registry::vanilla_blocks::STONE, &tag.parse::<Identifier>().unwrap());
        assert!(has("minecraft:logs_that_burn") && has("minecraft:logs"), "logs includes #logs_that_burn");
        assert!(has("minecraft:completes_find_tree_tutorial"), "which includes #logs");
        assert!(!has("minecraft:oak_logs"), "not the other way");
    }

    #[test]
    fn a_files_tag_is_created_and_replace_drops_what_came_before() {
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut graph = Graph::default();
        graph.add("item", "c:gems/ruby".into(), source("gems", &["minecraft:diamond"]));
        graph.add("item", "c:shiny".into(), source("gems", &["#c:gems/ruby", "minecraft:emerald"]));
        let mut replace = source("other", &["minecraft:stick"]);
        replace.replace = true;
        graph.add("item", "minecraft:stone_tool_materials".into(), replace);
        let mut errors = Vec::new();
        graph.resolve(&mut registry, true, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        let list = |t: &str| registry.items.iter_tag(&t.parse::<Identifier>().unwrap()).map(|i| i.key.to_string()).collect::<Vec<_>>();
        assert_eq!(list("c:shiny"), ["minecraft:diamond", "minecraft:emerald"]);
        assert_eq!(list("minecraft:stone_tool_materials"), ["minecraft:stick"]);
    }

    #[test]
    fn missing_entries_are_errors_unless_optional_and_cycles_are_named() {
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut graph = Graph::default();
        graph.add("item", "c:a".into(), source("gems", &["gems:rubby", "create:brass?", "#c:nothing?", "#c:b"]));
        graph.add("item", "c:b".into(), source("gems", &["#c:nope", "#c:a"]));
        let mut errors = Vec::new();
        graph.resolve(&mut registry, false, &mut errors);
        assert!(errors.is_empty(), "only the last pass reports: {errors:?}");
        graph.resolve(&mut registry, true, &mut errors);
        let all = errors.join("\n");
        assert!(all.contains("mod `gems`: data/gems/tags/x.json: tag c:a: \"gems:rubby\" is not in the item registry"), "{all}");
        assert!(all.contains("tag c:b includes #c:nope, which is not a item tag"), "{all}");
        assert!(all.contains("item tags include each other: #c:a → #c:b → #c:a"), "{all}");
        assert!(!all.contains("create:brass") && !all.contains("c:nothing"), "optional ones are skipped: {all}");
    }

    #[test]
    fn tag_files_are_read_strictly() {
        crate::bootstrap::init_globals();
        let registry = Registry::new_vanilla();
        let mods = ["gems"];
        let read = |text: &str| {
            let mut ctx = conditions::Ctx { mods: &mods, registry: &registry, tags_ready: false, warnings: Vec::new() };
            read_file("gems", "data/c/tags/item/x.json", text.as_bytes(), Some(&mut ctx))
        };
        let s = read(r##"{"values": ["diamond", "#c:gems", {"id": "create:brass", "required": false}]}"##).unwrap().unwrap();
        assert_eq!(s.values[0].id, "minecraft:diamond", "no namespace is minecraft's");
        assert!(s.values[1].include && !s.values[2].required);
        assert!(read(r#"{"values": [], "fabric:load_conditions": [{"condition": "fabric:all_mods_loaded", "values": ["create"]}]}"#).unwrap().is_none());
        for (text, want) in [
            ("[]", "JSON object"),
            ("{\"values\": [], \"surprise\": 1}", "unknown field \"surprise\""),
            ("{}", "no \"values\""),
            ("{\"values\": [1]}", "values[0]"),
            ("{\"values\": [\"Bad Id\"]}", "values[0]: \"Bad Id\""),
            ("{\"values\": [{\"id\": \"a\", \"weight\": 1}]}", "unknown field \"weight\""),
            ("{\"values\": [], \"replace\": \"yes\"}", "true or false"),
            ("{\"values\": [", "not valid JSON"),
        ] {
            let err = read(text).expect_err(text);
            assert!(err.contains(want), "{text}: {err}");
        }
    }
}
