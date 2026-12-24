//! Tests of dimensions that went, moved or got another name (step9j.md, 9j-5).

use steel_registry::dimension_type::DimensionType;
use steel_registry::vanilla_dimension_types::THE_END;

use super::*;
use crate::bootstrap::init_globals;
use crate::mods::weld_api::removal::tests::temp_save;

fn key(name: &str) -> Identifier {
    name.parse().unwrap()
}

fn toml(worlds: &str) -> WorldsConfig {
    init_globals();
    toml::from_str(&format!(
        "save_path = \"nowhere\"\nseed = \"1\"\n[domains.minecraft]\ndefault = true\n[[domains.minecraft.worlds]]\nname = \"overworld\"\ngenerator = \"minecraft:overworld\"\ndefault = true\n{worlds}"
    ))
    .unwrap()
}

fn resolved(config: &WorldsConfig) -> Result<ResolvedWorldsConfig, String> {
    config.validate_and_resolve(&WorldGeneratorRegistry::new_with_builtins().unwrap(), &WorldStorageRegistry::new_with_builtins().unwrap())
}

#[test]
fn a_removed_dimensions_world_is_left_out() {
    let known = |k: &Identifier| k.namespace == "old_mod";
    let old = "[[domains.minecraft.worlds]]\nname = \"depths\"\ngenerator = \"old_mod:depths\"\nconfig = { a = 1 }\n";
    let config = toml(&format!("nether_portal_target = \"depths\"\n{old}"));
    assert!(resolved(&config).is_err(), "SteelMC stops at it");
    let left = without_gone(&config, &[], &known).unwrap().unwrap();
    let names: Vec<_> = resolved(&left).unwrap().worlds.iter().map(|w| w.name.clone()).collect();
    assert_eq!(names, ["overworld"]);
    assert_eq!(left.domains["minecraft"].worlds[0].nether_portal_target, None);
    assert!(without_gone(&left, &[], &known).is_none(), "once is enough");
    // A name nobody ever had is a mistake of the admin's, and SteelMC says so.
    assert!(without_gone(&config, &[], &|_| false).is_none());
    // Without its default world a domain can't start.
    let main = toml("[domains.other]\n[[domains.other.worlds]]\nname = \"d\"\ndefault = true\ngenerator = \"old_mod:depths\"\n");
    let why = without_gone(&main, &[], &known).unwrap().unwrap_err();
    assert!(why.contains("default world of domain \"other\"") && why.contains("old_mod:depths"), "{why}");
    // A renamed one goes on under the world's own name.
    let renamed = [(key("old_mod:depths"), key("example_gems:ruby_depths"))];
    let now = without_gone(&toml(&old.replace("config = { a = 1 }", "")), &renamed, &|_| false).unwrap().unwrap();
    assert!(resolved(&now).unwrap().worlds.iter().any(|w| w.name == "depths" && w.generator == renamed[0].1));
}

fn dimension(name: &str, land: Land) -> Dimension {
    init_globals();
    let real = one(&key("example_gems:ruby_depths")).unwrap();
    let kind: &'static DimensionType = land.vanillas().1;
    Dimension { owner: "gems", key: key(name), land, kind, no_structures: false, ground: None, row: real.row, portal: None }
}

fn region(root: &Path, world: &str) -> PathBuf {
    let at = folder(root, &key(world));
    std::fs::create_dir_all(at.join("region")).unwrap();
    std::fs::write(at.join("level.toml"), "seed = 5\n").unwrap();
    at
}

#[test]
fn its_land_stays_and_comes_back() {
    let root = temp_save("dimension_gone").join("saves");
    let d = [dimension("gems:deep", Land::Overworld)];
    let world = key("minecraft:gems.deep");
    let mut list = BTreeMap::new();
    let there = |d: &'static [Dimension]| vec![(key("minecraft:gems.deep"), &d[0])];
    let d: &'static [Dimension] = Box::leak(Box::new(d));
    assert!(update(&root, &mut list, d, &there(d), &[]).is_empty());
    assert_eq!(list["gems:deep"], Lived { land: "overworld".into(), min_y: -64, height: 384, worlds: ["minecraft:gems.deep".to_owned()].into(), salt: 0, gone: false });
    let at = region(&root, "minecraft:gems.deep");

    // Taken out: said at every start, and nothing is touched.
    for _ in 0..2 {
        let said = update(&root, &mut list, &[], &[], &[]);
        assert!(said.len() == 1 && said[0].contains("world delete <saves folder> gems:deep"), "{said:?}");
    }
    assert!(list["gems:deep"].gone && at.join("level.toml").exists());
    assert!(update(&root, &mut list, d, &there(d), &[]).is_empty());
    assert!(!list["gems:deep"].gone);

    // Another land: of another height it stops, and of the same it's only said.
    lands_fit(&root, &list, &there(d)).unwrap();
    let nether = dimension("gems:deep", Land::Nether);
    let why = lands_fit(&root, &list, &[(world.clone(), &nether)]).unwrap_err();
    assert!(why.contains("nether, was overworld") && why.contains("world reset"), "{why}");
    list.get_mut("gems:deep").unwrap().land = "nether".into();
    (list.get_mut("gems:deep").unwrap().min_y, list.get_mut("gems:deep").unwrap().height) = (THE_END.min_y, THE_END.height);
    lands_fit(&root, &list, &[(world, &dimension("gems:deep", Land::End))]).unwrap();

    // Listed in worlds.toml under another name: the old land is named, until it's gone.
    let said = update(&root, &mut list, d, &[(key("minecraft:deep"), &d[0])], &[]);
    assert!(said.len() == 1 && said[0].contains("is in minecraft:deep now"), "{said:?}");
    std::fs::remove_dir_all(&at).unwrap();
    assert!(update(&root, &mut list, d, &[(key("minecraft:deep"), &d[0])], &[]).is_empty());
    assert_eq!(list["gems:deep"].worlds, ["minecraft:deep".to_owned()].into());
}

#[test]
fn a_renamed_dimension_keeps_its_land() {
    let root = temp_save("dimension_renamed").join("saves");
    let old = region(&root, "minecraft:gems.deep");
    let moved = [(key("minecraft:gems.deep"), key("minecraft:gems.deeper"))];
    move_folders(&root, &moved).unwrap();
    let new = folder(&root, &moved[0].1);
    assert!(!old.exists() && new.join("level.toml").exists());
    move_folders(&root, &moved).unwrap();
    // Two of them: the new one counts, the old one stays.
    region(&root, "minecraft:gems.deep");
    move_folders(&root, &moved).unwrap();
    assert!(old.exists() && new.exists());
}

#[test]
fn an_admin_deletes_and_resets() {
    init_globals();
    let root = temp_save("dimension_clear").join("saves");
    let at = region(&root, "minecraft:gems.deep");
    let ours = region(&root, "minecraft:example_gems.ruby_depths");
    let mut list = ContentList::default();
    let lived = |w: &str| Lived { worlds: [w.to_owned()].into(), ..Lived::default() };
    list.dimensions.insert("gems:deep".into(), Lived { gone: true, ..lived("minecraft:gems.deep") });
    list.dimensions.insert("example_gems:ruby_depths".into(), lived("minecraft:example_gems.ruby_depths"));
    list.mods.insert("gems".into(), content::ModContent { pending: vec!["minecraft/worlds/gems.deep".into(), "minecraft/worlds/other".into()], ..Default::default() });
    let path = root.join(content::FILE);
    list.write(&path).unwrap();
    assert_eq!(ContentList::read(&path).unwrap(), list);

    assert!(clear(&root, "gems:nothing", false, None).unwrap_err().contains("gems:deep"));
    assert!(clear(&root, "example_gems:ruby_depths", false, None).unwrap_err().contains("reset"));
    let said = clear(&root, "gems:deep", false, None).unwrap();
    assert!(!at.exists() && said.contains("weld-dimension"), "{said}");
    let now = ContentList::read(&path).unwrap();
    assert!(!now.dimensions.contains_key("gems:deep"));
    assert_eq!(now.mods["gems"].pending, ["minecraft/worlds/other"]);
    clear(&root, "example_gems:ruby_depths", true, Some(7)).unwrap();
    assert!(!ours.exists());
    assert_eq!(salts(&root), [("example_gems:ruby_depths".to_owned(), 7)].into());
    // Its backups hold both, whole.
    let backups = swap::backups_dir(&root);
    let kept = std::fs::read_dir(&backups).unwrap().filter_map(Result::ok).filter(|b| b.path().join("minecraft/worlds").is_dir()).count();
    assert_eq!(kept, 2);
}

/// A player in a dimension that's gone: their file is kept as it was, once.
#[test]
fn players_files_are_kept_aside() {
    use crate::player::player_data_storage::encode_player_file;
    use crate::test_support::{TestPlayerBuilder, fresh_test_world};

    init_globals();
    let root = temp_save("dimension_players").join("saves");
    let dir = root.join("minecraft/players/data");
    std::fs::create_dir_all(&dir).unwrap();
    let fixture = fresh_test_world("dimension_players");
    let player = TestPlayerBuilder::new(std::sync::Arc::clone(&fixture.world), "Deep", 4107).build();
    let mut file = PlayerDataFile::from_persistent(&crate::player::player_data::PersistentPlayerData::from_player(&player)).unwrap();
    for (name, world) in [("a.dat", "minecraft:gems.deep"), ("b.dat", "minecraft:overworld")] {
        file.world = world.to_owned();
        std::fs::write(dir.join(name), encode_player_file(&file).unwrap()).unwrap();
    }
    let mut list: BTreeMap<_, _> = [("gems:deep".to_owned(), Lived { worlds: ["minecraft:gems.deep".to_owned()].into(), ..Lived::default() })].into();
    let said = update(&root, &mut list, &[], &[], &[]);
    assert!(said.len() == 1 && said[0].starts_with("1 player(s) were in gems:deep"), "{said:?}");
    let backup = std::fs::read_dir(swap::backups_dir(&root)).unwrap().next().unwrap().unwrap().path();
    let kept = std::fs::read(backup.join("minecraft/players/data/a.dat")).unwrap();
    assert_eq!(decode_player_file(&kept).unwrap().world, "minecraft:gems.deep");
    assert!(update(&root, &mut list, &[], &[], &[]).is_empty(), "once");
}
