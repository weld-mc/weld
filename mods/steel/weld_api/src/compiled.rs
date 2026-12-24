//! Packages' machine code, kept between starts in `weld-cache/` (step10.md, A): compiling is most of what a package costs at a start.
//!
//! Loading machine code skips the sandbox, so only what this server compiled itself is loaded, and each file is checked against the sum
//! it was written with: damage on the disk must not run. (Wasmtime's own cache doesn't check that.) Deleting the folder is always safe.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use sha2::{Digest, Sha256};
use wasmtime::Engine;
use wasmtime::component::Component;

/// Beside `mods/`.
const DIR: &str = "weld-cache";
const ENDING: &str = "compiled";
/// A file still being written.
const PART: &str = "part";
const SUM: usize = 32;

/// The folder, and which of its files this start used.
pub(crate) struct Cache {
    dir: Option<PathBuf>,
    used: HashSet<PathBuf>,
    said: bool,
}

impl Cache {
    /// The server's; none in tests, which share a folder.
    pub(crate) fn of_server() -> Self {
        Self::at(if cfg!(test) { None } else { Some(DIR.into()) })
    }

    pub(crate) fn at(dir: Option<PathBuf>) -> Self {
        Self { dir, used: HashSet::new(), said: false }
    }

    /// A package's code, ready to run.
    pub(crate) fn component(&mut self, engine: &Engine, wasm: &[u8]) -> wasmtime::Result<Component> {
        let Some(dir) = self.dir.clone() else { return Component::new(engine, wasm) };
        let file = dir.join(name(engine, wasm));
        self.used.insert(file.clone());
        if let Some(code) = read(&file) {
            match load(engine, &code) {
                Ok(component) => return Ok(component),
                Err(e) => log::warn!("[Weld API] {} doesn't load, so that mod is compiled again: {e:#}", file.display()),
            }
        }
        let code = engine.precompile_component(wasm)?;
        if let Err(e) = write(&dir, &file, &code)
            && !std::mem::replace(&mut self.said, true)
        {
            log::warn!("[Weld API] can't keep compiled mods in {} ({e}), so each start takes longer", dir.display());
        }
        load(engine, &code)
    }

    /// All packages are loaded: deletes what none of them used (an older version's code, a mod taken out, another wasmtime's).
    pub(crate) fn clean(self) {
        let Some(files) = self.dir.and_then(|dir| std::fs::read_dir(dir).ok()) else { return };
        for file in files.flatten().map(|f| f.path()) {
            let ends = |ending: &str| file.extension().is_some_and(|e| e == ending);
            // A new one may be another server's, being written right now.
            let left_behind = || file.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age.as_secs() > 3600));
            if (ends(ENDING) || ends(PART) && left_behind()) && !self.used.contains(&file) && let Err(e) = std::fs::remove_file(&file) {
                log::debug!("[Weld API] {} stays: {e}", file.display());
            }
        }
    }
}

/// The file's name: the package's code, and wasmtime's own statement of which compiled code fits (its version, the processor's features,
/// the settings).
fn name(engine: &Engine, wasm: &[u8]) -> String {
    struct Sha(Sha256);
    impl Hasher for Sha {
        fn write(&mut self, bytes: &[u8]) {
            self.0.update(bytes);
        }
        fn finish(&self) -> u64 {
            unreachable!("only the whole sum is read")
        }
    }
    let mut sha = Sha(Sha256::new());
    engine.precompile_compatibility_hash().hash(&mut sha);
    sha.0.update(wasm);
    let sum: String = sha.0.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("{sum}.{ENDING}")
}

/// The code in a file, if it's what was written.
fn read(file: &Path) -> Option<Vec<u8>> {
    let mut all = std::fs::read(file).ok()?;
    let whole = all.len() > SUM && Sha256::digest(&all[SUM..])[..] == all[..SUM];
    if !whole {
        log::warn!("[Weld API] {} is damaged, so that mod is compiled again", file.display());
        return None;
    }
    all.drain(..SUM);
    Some(all)
}

/// Aside first, then renamed: a stop halfway leaves no half file under the name that's read.
fn write(dir: &Path, file: &Path, code: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let part = file.with_extension(format!("{}-{}.{PART}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut all = Sha256::digest(code).to_vec();
    all.extend(code);
    std::fs::write(&part, all).and_then(|()| std::fs::rename(&part, file)).inspect_err(|_| drop(std::fs::remove_file(&part)))
}

fn load(engine: &Engine, code: &[u8]) -> wasmtime::Result<Component> {
    // SAFETY: `code` comes from `precompile_component` of this program, now or at an earlier start: `read` checked it against the sum
    // it was written with, and wasmtime checks that it was compiled for this version, processor and settings.
    unsafe { Component::deserialize(engine, code) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("weld-compiled-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn files(dir: &Path) -> Vec<PathBuf> {
        let mut files: Vec<_> = std::fs::read_dir(dir).map(|d| d.flatten().map(|f| f.path()).collect()).unwrap_or_default();
        files.sort();
        files
    }

    const ONE: &[u8] = br#"(component (core module $m (func (export "f") (result i32) i32.const 1)) (core instance $i (instantiate $m)) (func (export "f") (result u32) (canon lift (core func $i "f"))))"#;

    fn answer(engine: &Engine, component: &Component) -> u32 {
        let mut store = wasmtime::Store::new(engine, ());
        let instance = wasmtime::component::Linker::new(engine).instantiate(&mut store, component).unwrap();
        instance.get_typed_func::<(), (u32,)>(&mut store, "f").unwrap().call(&mut store, ()).unwrap().0
    }

    #[test]
    fn compiled_code_is_kept_and_checked() {
        let (engine, dir) = (Engine::default(), folder("kept"));
        let start = |wasm: &[u8]| {
            let mut cache = Cache::at(Some(dir.clone()));
            let got = answer(&engine, &cache.component(&engine, wasm).unwrap());
            cache.clean();
            got
        };
        assert_eq!(start(ONE), 1);
        let [file] = &files(&dir)[..] else { panic!("one file, no part") };
        let good = std::fs::read(file).unwrap();

        // The next start reads it.
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        let set_old = || std::fs::File::options().write(true).open(file).unwrap().set_modified(old).unwrap();
        let is_old = || std::fs::metadata(file).unwrap().modified().unwrap() == old;
        set_old();
        assert_eq!(start(ONE), 1);
        assert!(is_old(), "not written again");

        // One damaged byte anywhere, or a cut-off file: compiled again and written anew (bugs P1, P2).
        let step = good.len() / 40;
        for at in (0..good.len()).step_by(step).chain([SUM - 1, SUM, good.len() - 1]) {
            let mut bad = good.clone();
            bad[at] ^= 1;
            std::fs::write(file, bad).unwrap();
            assert_eq!(start(ONE), 1, "byte {at}");
            assert!(std::fs::read(file).unwrap() == good, "byte {at}: written anew");
        }
        for len in [0, 5, SUM, SUM + 1, good.len() - 1] {
            std::fs::write(file, &good[..len]).unwrap();
            assert_eq!(start(ONE), 1, "cut to {len}");
            assert!(std::fs::read(file).unwrap() == good, "cut to {len}: written anew");
        }

        // Whole by its sum, but nothing wasmtime knows.
        let mut other = Sha256::digest(b"something else").to_vec();
        other.extend(b"something else");
        std::fs::write(file, other).unwrap();
        assert_eq!(start(ONE), 1);

        // An update: the old code goes, a file that isn't ours stays.
        std::fs::write(dir.join("notes.txt"), "mine").unwrap();
        std::fs::write(dir.join("x.1-0.part"), "left by a stop").unwrap();
        std::fs::File::options().write(true).open(dir.join("x.1-0.part")).unwrap().set_modified(old).unwrap();
        std::fs::write(dir.join("y.2-0.part"), "another server's, just now").unwrap();
        let two = String::from_utf8_lossy(ONE).replace("i32.const 1", "i32.const 2");
        assert_eq!(start(two.as_bytes()), 2);
        let left = files(&dir);
        assert_eq!(left.len(), 3, "{left:?}");
        assert!(!left.contains(file) && ["notes.txt", "y.2-0.part"].iter().all(|n| left.iter().any(|f| f.ends_with(n))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn another_setting_compiles_again() {
        let mut config = wasmtime::Config::new();
        config.epoch_interruption(true);
        assert_ne!(name(&Engine::default(), ONE), name(&Engine::new(&config).unwrap(), ONE));
    }

    #[test]
    fn two_starts_at_once_and_a_folder_that_cant_be_written() {
        let (engine, dir) = (Engine::default(), folder("two"));
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..5 {
                        let mut cache = Cache::at(Some(dir.clone()));
                        assert_eq!(answer(&engine, &cache.component(&engine, ONE).unwrap()), 1);
                        cache.clean();
                    }
                });
            }
        });
        assert_eq!(files(&dir).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
        // A file where the folder would be.
        std::fs::write(&dir, "").unwrap();
        let mut cache = Cache::at(Some(dir.clone()));
        assert_eq!(answer(&engine, &cache.component(&engine, ONE).unwrap()), 1);
        assert!(cache.said);
        cache.clean();
        let _ = std::fs::remove_file(&dir);
    }
}
