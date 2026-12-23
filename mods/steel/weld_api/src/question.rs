//! Removing mods from a world, step 7f-4 (design: `docs/design/removal.md` §1-§3, §7): the start's whole
//! removal path. Before any world loads, the start check:
//! 1. takes the save's lock (in `start_check`), then resumes a removal a crash interrupted (§7);
//! 2. splits the content list's problems: anything no removal fixes stops the start, as before;
//! 3. leaves pending names (content only in folders this server doesn't load) alone, with one log line;
//! 4. for the rest, follows `missing_mods`: `"stop"` stops; `"ask"` (the default) scans, asks on the console and
//!    waits; `"remove"` scans and goes on;
//! 5. converts and verifies the affected files, then backs them up and swaps them in (7f-2, 7f-3);
//! 6. keeps a missing mod's saved data (9c), unless the answer was `all` or `remove_mod_data` is set: then it's
//!    deleted too, after a backup.
//!
//! The console: while a question is open, a `head` hook on the console's `dispatch_command` hands each typed
//! line to it (nothing else sees it); an `arg` hook on the plain console's reader notes when its input ends (no
//! one can answer); an `arg` hook on `service_keys.start` keeps the server's cancel token, so Ctrl-C stops the
//! wait.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use steel_utils::Identifier;
use tokio_util::sync::CancellationToken;

use super::content::{self, ContentList, Removed};
use super::convert::{self, WorldDir};
use super::migrate::Migrations;
use super::removal::{self, FileKind, Names};
use super::swap::{self, Resume, SWAP_RETRY};
use crate::chunk_saver::registry::WorldStorageOutput;
use crate::config::{ResolvedWorldsConfig, WorldStorageConfig};

/// What the start does when the world has content this server no longer has (`missing_mods` in
/// `config/weld/weld_api.toml`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MissingMods {
    /// Scan, then ask on the console and wait for an answer.
    #[default]
    Ask,
    /// Scan and remove without asking.
    Remove,
    /// Stop the start (the world isn't touched).
    Stop,
}

const SETTING: &str = "missing_mods in config/weld/weld_api.toml";

/// An answer on the console.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    Yes,
    No,
    /// Yes, and delete the missing mods' saved data too (offered only where it means something).
    All,
}

// ---------------------------------------------------------------------------------------------------------
// The console hooks.

static OPEN: Mutex<Option<Sender<String>>> = Mutex::new(None);
static CLOSED: AtomicBool = AtomicBool::new(false);
static CANCEL: OnceLock<CancellationToken> = OnceLock::new();
static WORLDS: Mutex<Option<ResolvedWorldsConfig>> = Mutex::new(None);

/// Hook (`head` on the console's `dispatch_command`): while a question is open, the line is its answer.
pub fn console_line(message: &mut String) -> Option<()> {
    let open = OPEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let tx = open.as_ref()?;
    log::info!("> {message}"); // SteelMC's own echo is skipped with the rest
    let _ = tx.send(std::mem::take(message));
    Some(())
}

/// Hook (`arg` on `spawn_blocking` in the plain console's reader): when its input ends, nobody can answer.
pub fn console_reader<F: FnOnce() + Send + 'static>(reader: F) -> impl FnOnce() + Send + 'static {
    move || {
        reader();
        CLOSED.store(true, Ordering::SeqCst);
    }
}

/// Hook (`arg` on `service_keys.start(...)` in `Server::new_with_commands`): the server's cancel token.
pub fn capture_cancel(token: CancellationToken) -> CancellationToken {
    let _ = CANCEL.set(token.clone());
    token
}

/// Keeps the resolved worlds (exact region folders, each world's dimension) for the start check.
pub fn capture_worlds(worlds: &ResolvedWorldsConfig) {
    *WORLDS.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(worlds.clone());
}

fn cancelled() -> bool {
    CANCEL.get().is_some_and(CancellationToken::is_cancelled)
}

/// Asks on the server's console and waits for yes or no (or `all`, when `all` is offered). Runs on the start's
/// thread, which may block: with a multi-thread runtime its other work moves elsewhere meanwhile.
pub fn ask_console(question: &str, all: bool) -> Result<Reply, String> {
    let wait = || -> Result<Reply, String> {
        let (tx, rx) = mpsc::channel();
        *OPEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(tx);
        struct Close;
        impl Drop for Close {
            fn drop(&mut self) {
                *OPEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            }
        }
        let _close = Close;
        for line in question.lines() {
            log::warn!("{line}");
        }
        let mut reminded = Instant::now();
        loop {
            if cancelled() {
                return Err("Weld: the start was stopped; nothing in the world was changed.".into());
            }
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(line) => match line.trim().to_ascii_lowercase().as_str() {
                    "yes" | "y" => return Ok(Reply::Yes),
                    "no" | "n" => return Ok(Reply::No),
                    "all" if all => return Ok(Reply::All),
                    _ => {
                        for line in question.lines() {
                            log::warn!("{line}");
                        }
                    }
                },
                Err(RecvTimeoutError::Timeout) => {
                    if CLOSED.load(Ordering::SeqCst) {
                        return Err(format!(
                            "{question}\nWeld: nobody can answer on this console (its input is closed). Set {SETTING} \
                             to \"remove\" or \"stop\"."
                        ));
                    }
                    if reminded.elapsed() >= Duration::from_mins(1) {
                        log::warn!("Weld: waiting for an answer: type yes{} or no.", if all { ", all" } else { "" });
                        reminded = Instant::now();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return Err("Weld: the console's answer channel closed".into()),
            }
        }
    };
    match tokio::runtime::Handle::try_current().map(|h| h.runtime_flavor()) {
        Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(wait),
        _ => wait(),
    }
}

// ---------------------------------------------------------------------------------------------------------
// The worlds.

/// The worlds the start knows: configured ones (exact region folders, real `min_y`), and world folders in the
/// save that no configured world uses (scanned and reported, never converted: their `min_y` is unknown).
#[derive(Debug, Default, Clone)]
pub struct Worlds {
    pub configured: Vec<WorldDir>,
    pub unconfigured: Vec<PathBuf>,
}

impl Worlds {
    /// From the resolved worlds and their storage (RAM-only worlds have no files).
    #[must_use]
    pub fn resolved(root: &Path, config: &ResolvedWorldsConfig, outputs: &FxHashMap<Identifier, WorldStorageOutput>) -> Self {
        let mut configured = Vec::new();
        for world in &config.worlds {
            if let Some(WorldStorageOutput { storage: WorldStorageConfig::Disk { path }, .. }) = outputs.get(&world.key) {
                configured.push(WorldDir { region: PathBuf::from(path), min_y: world.generator_config.dimension_type().min_y });
            }
        }
        Self::with_unconfigured(root, configured)
    }

    /// Adds every `<save root>/<domain>/worlds/<name>/region` no configured world uses.
    #[must_use]
    pub fn with_unconfigured(root: &Path, configured: Vec<WorldDir>) -> Self {
        let mut unconfigured = Vec::new();
        for region in removal::default_region_dirs(root).unwrap_or_default() {
            if !configured.iter().any(|w| same_dir(&w.region, &region)) {
                unconfigured.push(region);
            }
        }
        Self { configured, unconfigured }
    }

    fn is_configured(&self, dir: &Path) -> bool {
        self.configured.iter().any(|w| same_dir(&w.region, dir))
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// Where `.weld-new` files may be: the region folders and each domain's player folders.
fn work_dirs(root: &Path, worlds: &Worlds) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = worlds.configured.iter().map(|w| w.region.clone()).collect();
    if let Ok(entries) = std::fs::read_dir(root) {
        for domain in entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()) {
            out.push(domain.join("players").join("data"));
            out.push(domain.join("players").join("stats"));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------
// The start.

/// Every name in a content list, as a removal's mark has them (`Mark::names`).
fn names_in(list: &ContentList) -> BTreeSet<String> {
    list.mods.values().flat_map(|m| m.blocks.keys().chain(m.items.keys()).cloned().chain(content::each(&m.entries).map(|(kind, n)| format!("{kind} {n}")))).collect()
}

/// The start's removal path (see the module's doc). `answer` asks the admin (the console in the server); `now`
/// is this server's content. On success the save's content list matches this server's content.
pub fn start(
    root: &Path,
    worlds: &Worlds,
    now: &ContentList,
    migrations: &Migrations,
    missing: MissingMods,
    remove_data: bool,
    answer: &mut dyn FnMut(&str, bool) -> Result<Reply, String>,
    stop_requested: &dyn Fn() -> bool,
) -> Result<(), String> {
    let path = root.join(content::FILE);
    let registered = names_in(now);
    // §7: an interrupted removal first.
    let dirs = work_dirs(root, worlds);
    let is_registered = |n: &str| registered.contains(n);
    let mut resumed = swap::resume(root, &dirs, &is_registered, None, SWAP_RETRY)?;
    if let Resume::NeedsAnswer { names } = &resumed {
        let question = format!(
            "Weld: a removal of {} was interrupted, but it's installed again.\nFinish removing it from the world (yes), \
             or keep it and undo the removal (no)? ({SETTING} answers this ahead of time.)",
            names.join(", ")
        );
        let finish = match missing {
            MissingMods::Remove => true,
            MissingMods::Stop => return Err(format!("{question}\nWeld: stopped ({SETTING} is \"stop\").")),
            MissingMods::Ask => answer(&question, false)? != Reply::No,
        };
        resumed = swap::resume(root, &dirs, &is_registered, Some(!finish), SWAP_RETRY)?;
    }
    match &resumed {
        Resume::Nothing { leftovers: 0 } => {}
        Resume::Nothing { leftovers } => log::info!("[Weld API] deleted {leftovers} file(s) an interrupted removal left"),
        Resume::StartedOver => log::warn!("Weld: a removal was interrupted while backing up; nothing had been replaced"),
        Resume::Finished { backup } => log::warn!("Weld: finished an interrupted removal (backup: {})", backup.display()),
        Resume::Restored => log::warn!("Weld: undid an interrupted removal; the world is as it was"),
        Resume::NeedsAnswer { .. } => unreachable!("answered above"),
    }

    // §1: the problems, split.
    let saved = ContentList::read(&path)?;
    let (mut removed, other) = saved.split(now, migrations);
    if !other.is_empty() {
        return Err(content::stop_message(&other, &path));
    }
    // Pending names whose folders this server still doesn't load: one line, no question.
    let waits = |m: &content::RemovedMod| {
        !m.pending.is_empty() && !m.pending.iter().any(|f| worlds.is_configured(&root.join(f).join("region")))
    };
    let pending_only: Vec<String> = removed.mods.iter().filter(|(_, m)| waits(m)).map(|(id, _)| id.clone()).collect();
    for id in &pending_only {
        let m = removed.mods.remove(id).expect("listed above");
        log::warn!(
            "Weld: content of `{id}` may still be in {} (not loaded by this server); it's removed when that's configured again",
            m.pending.join(", ")
        );
    }
    if !removed.is_empty() {
        remove(root, worlds, &removed, missing, remove_data, answer, stop_requested)?;
    }

    // The list now: what was saved (less what was removed) and this server's content.
    let saved = ContentList::read(&path)?;
    let (left, other) = saved.split(now, migrations);
    let still: Vec<&String> = left.mods.iter().filter(|(_, m)| !waits(m)).map(|(id, _)| id).collect();
    if !other.is_empty() || !still.is_empty() {
        return Err(content::stop_message(&left.messages().into_iter().chain(other).collect::<Vec<_>>(), &path));
    }
    let merged = saved.union(now);
    if merged != saved {
        merged.write(&path)?;
    }
    Ok(())
}

/// Scans, asks (or not), converts, verifies and applies.
fn remove(
    root: &Path,
    worlds: &Worlds,
    removed: &Removed,
    missing: MissingMods,
    remove_data: bool,
    answer: &mut dyn FnMut(&str, bool) -> Result<Reply, String>,
    stop_requested: &dyn Fn() -> bool,
) -> Result<(), String> {
    // Mods that are gone entirely: their saved data is the question's third answer. (A mod that's still here and
    // only stopped making something keeps its data.)
    let gone: BTreeSet<String> = removed.mods.iter().filter(|(_, m)| m.missing).map(|(id, _)| id.clone()).collect();
    let lines: Vec<String> = removed.messages().iter().map(|m| format!("  - {m}")).collect();
    if missing == MissingMods::Stop {
        return Err(format!(
            "Weld: this world has content this server doesn't have any more:\n{}\nWeld: stopped ({SETTING} is \"stop\"). \
             Re-add what's missing, or set it to \"ask\" or \"remove\".",
            lines.join("\n")
        ));
    }
    log::info!("[Weld API] scanning the world for removed content...");
    let started = Instant::now();
    let names = Names::of(removed);
    let mut dirs: Vec<PathBuf> = worlds.configured.iter().map(|w| w.region.clone()).collect();
    dirs.extend(worlds.unconfigured.iter().cloned());
    let found = removal::scan(root, &dirs, &names).map_err(|e| format!("Weld: the scan failed: {e}"))?;
    let took = started.elapsed();

    // Content in folders this server can't convert now stays pending (§1).
    let mut pending: Vec<String> = Vec::new();
    let mut convertible = removal::Scan { mentions: Vec::new(), ..removal::Scan::default() };
    for a in &found.affected {
        let dir = a.path.parent().unwrap_or(root);
        if a.kind == FileKind::Region && !worlds.is_configured(dir) {
            let world = dir.parent().unwrap_or(dir);
            let rel = world.strip_prefix(root).unwrap_or(world).to_string_lossy().replace('\\', "/");
            if !pending.contains(&rel) {
                pending.push(rel);
            }
        } else {
            convertible.affected.push(a.clone());
        }
    }
    for (file, why) in &found.skipped {
        if why.contains("overlapping") || why.contains("invalid") || why.contains("past the end") {
            pending.push(file.strip_prefix(root).unwrap_or(file).to_string_lossy().replace('\\', "/"));
        }
    }

    // Nothing this server can convert: nothing to ask. The names leave the list, or wait (pending) where
    // folders it doesn't load still hold them.
    if convertible.affected.is_empty() {
        if pending.is_empty() {
            log::info!("[Weld API] none of the removed content is left in the world: its names leave the content list");
        } else {
            log::warn!(
                "Weld: removed content is only in {}, which this server doesn't load; it's removed when that's configured",
                pending.join(", ")
            );
        }
        let path = root.join(content::FILE);
        let mut list = ContentList::read(&path)?;
        list.drop_removed(&mods_of(removed), &pending);
        list.write(&path)?;
        if remove_data {
            forget_data(root, worlds, &gone);
        }
        return Ok(());
    }

    let chunks: usize = convertible.affected.iter().map(|a| a.chunks).sum();
    let regions: BTreeSet<&Path> =
        convertible.affected.iter().filter(|a| a.kind == FileKind::Region).filter_map(|a| a.path.parent()).collect();
    let players = convertible.affected.iter().filter(|a| a.kind != FileKind::Region).count();
    let mut question = format!(
        "Weld: this world has content this server doesn't have any more:\n{}\n  Found in {chunks} chunk(s) in {} world(s) \
         and {players} player file(s) (scanned {} chunk(s) in {:.1} s).",
        lines.join("\n"),
        regions.len(),
        found.chunks,
        took.as_secs_f64()
    );
    let inside: usize = convertible.totals().iter().filter(|(k, _)| k.ends_with(removal::ITEMS_IN)).map(|(_, n)| n).sum();
    if removed.unkept().next().is_some() {
        question.push_str(&format!("\n  Blocks that don't keep items any more still hold {inside} item(s): these disappear, the blocks stay."));
    }
    for (file, mentioned) in &found.mentions {
        let m: Vec<&str> = mentioned.iter().map(String::as_str).collect();
        question.push_str(&format!("\n  Also named in {} (not changed): {}", file.display(), m.join(", ")));
    }
    for p in &pending {
        question.push_str(&format!("\n  Also in {p}, which this server can't convert now: left as it is, converted later."));
    }
    let backups = swap::backups_dir(root);
    question.push_str(&format!(
        "\nRemove it from this world? Its blocks become air (with what's inside them), its items disappear, and other items lose what they had from it.\n\
         Only the affected files are changed; they're backed up first to {}.",
        backups.display()
    ));
    let offer_all = !gone.is_empty() && !remove_data;
    if gone.is_empty() {
        question.push_str(&format!("\nType yes to remove, no to stop. ({SETTING} answers this ahead of time.)"));
    } else if remove_data {
        question.push_str(&format!(
            "\nTheir saved data is deleted too (remove_mod_data is true).\nType yes to remove, no to stop. ({SETTING} \
             answers this ahead of time.)"
        ));
    } else {
        question.push_str(&format!(
            "\nType yes to remove (their saved data is kept, for when they come back), all to also delete their saved \
             data, no to stop. ({SETTING} answers this ahead of time.)"
        ));
    }
    let mut delete_data = remove_data;
    match missing {
        MissingMods::Ask => match answer(&question, offer_all)? {
            Reply::No => {
                return Err("Weld: stopped at your answer; nothing in the world was changed. Re-add the missing mods, or \
                            answer yes at the next start."
                    .into());
            }
            Reply::All => delete_data = true,
            Reply::Yes => {}
        },
        MissingMods::Remove => {
            for line in question.lines() {
                log::warn!("{line}");
            }
            log::warn!("Weld: removing it ({SETTING} is \"remove\").");
        }
        MissingMods::Stop => unreachable!("stopped above"),
    }

    let files: Vec<PathBuf> = convertible.affected.iter().map(|a| a.path.clone()).collect();
    swap::check_space(root, &files, &swap::free_space)?;
    log::info!("[Weld API] converting {} file(s)...", files.len());
    let converted = convert::convert_all(&convertible, &worlds.configured, &names).map_err(|failed| {
        format!(
            "Weld: removing the content failed, and nothing in the world was changed. Please report this to Weld:\n  - {}",
            failed.join("\n  - ")
        )
    })?;
    if stop_requested() {
        for c in &converted {
            let _ = std::fs::remove_file(&c.new);
        }
        return Err("Weld: the start was stopped; nothing in the world was changed.".into());
    }
    for c in converted.iter().filter(|c| !c.notes.is_empty()) {
        log::warn!("Weld: {}: {}", c.original.display(), c.notes.join("; "));
    }
    let applied = swap::apply(root, &converted, removed, &pending, SWAP_RETRY)?;
    log::warn!(
        "Weld: removed the content from {} file(s); the originals are backed up in {}",
        applied.files,
        applied.backup.display()
    );
    if delete_data {
        forget_data(root, worlds, &gone);
    }
    Ok(())
}

/// The world folders: each region folder's parent.
fn world_dirs(worlds: &Worlds) -> Vec<PathBuf> {
    worlds.configured.iter().map(|w| &w.region).chain(&worlds.unconfigured).filter_map(|r| r.parent()).map(Path::to_path_buf).collect()
}

/// Deletes these mods' saved data (after the content is removed). A failure is logged, not a reason to stop: the
/// content is already gone, and `weld steel world forget` finishes it.
fn forget_data(root: &Path, worlds: &Worlds, mods: &BTreeSet<String>) {
    if mods.is_empty() {
        return;
    }
    let ids = mods.iter().map(String::as_str).collect::<Vec<_>>().join(", ");
    match super::saved::forget(root, &world_dirs(worlds), mods) {
        Ok(forgot) => {
            for (file, why) in &forgot.unreadable {
                log::warn!("Weld: couldn't read the saved mod data in {} ({why}); left as it is", file.display());
            }
            match &forgot.backup {
                Some(backup) => log::warn!(
                    "Weld: deleted {} saved data entr{} of {ids} from {} file(s); the originals are backed up in {}",
                    forgot.entries,
                    if forgot.entries == 1 { "y" } else { "ies" },
                    forgot.files,
                    backup.display()
                ),
                None => log::info!("[Weld API] {ids} had no saved data"),
            }
        }
        Err(e) => log::error!("{e}\nWeld: `weld steel world forget` deletes what's left of {ids}'s saved data."),
    }
}

fn mods_of(removed: &Removed) -> Vec<swap::MarkMod> {
    removed
        .mods
        .iter()
        .map(|(id, m)| swap::MarkMod {
            id: id.clone(),
            missing: m.missing,
            blocks: m.blocks.iter().cloned().collect(),
            items: m.items.iter().cloned().collect(),
            entries: m.entries.clone(),
            unkept: m.unkept.iter().cloned().collect(),
        })
        .collect()
}

/// The server's start: the worlds from the hooks, the answer from the console, the setting from the config.
pub fn start_server(
    root: &Path,
    outputs: &FxHashMap<Identifier, WorldStorageOutput>,
    registered: &super::Registered,
) -> Result<(), String> {
    let config = WORLDS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    let worlds = match &config {
        Some(c) => Worlds::resolved(root, c, outputs),
        None => Worlds::with_unconfigured(root, convert::default_worlds(root).unwrap_or_default()),
    };
    let now = ContentList::current(registered, &registered.versions());
    let settings = super::companion::settings();
    start(root, &worlds, &now, &registered.migrations, settings.missing_mods, settings.remove_mod_data, &mut ask_console, &cancelled)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;

    use super::*;
    use crate::mods::weld_api::content::{BlockContent, ItemContent, ModContent};
    use crate::mods::weld_api::removal::tests::{gems, temp_save, write_gems_world};

    /// A save whose world holds Example Gems' ore and rubies, and whose list says it was played with them.
    fn gems_save(name: &str) -> (PathBuf, PathBuf) {
        crate::bootstrap::init_globals();
        let root = temp_save(name).join("saves");
        let file = write_gems_world(&root);
        let mut m = ModContent { version: "0.1.0".into(), ..ModContent::default() };
        m.blocks.insert("example_gems:ruby_ore".into(), BlockContent { looks_like: "minecraft:redstone_ore".into(), ..BlockContent::default() });
        m.items.insert("example_gems:ruby".into(), ItemContent { looks_like: "minecraft:emerald".into() });
        let mut list = ContentList::default();
        list.mods.insert("example_gems".into(), m);
        list.write(&root.join(content::FILE)).unwrap();
        (root, file)
    }

    fn configured(root: &Path) -> Worlds {
        Worlds::with_unconfigured(root, vec![WorldDir { region: root.join("minecraft/worlds/overworld/region"), min_y: 0 }])
    }

    /// This server: Example Gems isn't installed.
    fn now() -> ContentList {
        ContentList::default()
    }

    fn run(root: &Path, worlds: &Worlds, missing: MissingMods, reply: Option<bool>, asked: &Cell<usize>) -> Result<(), String> {
        let reply = reply.map(|yes| if yes { Reply::Yes } else { Reply::No });
        run_with(root, worlds, missing, false, reply, asked).map(|_| ())
    }

    /// Runs the start; returns the questions asked, with whether `all` was offered.
    fn run_with(
        root: &Path,
        worlds: &Worlds,
        missing: MissingMods,
        remove_data: bool,
        reply: Option<Reply>,
        asked: &Cell<usize>,
    ) -> Result<Vec<(String, bool)>, String> {
        let mut questions = Vec::new();
        start(root, worlds, &now(), &Migrations::default(), missing, remove_data, &mut |q, all| {
            asked.set(asked.get() + 1);
            questions.push((q.to_owned(), all));
            reply.ok_or_else(|| "no console".to_owned())
        }, &|| false)?;
        Ok(questions)
    }

    fn clean(root: &Path) -> bool {
        let found = removal::scan(root, &removal::default_region_dirs(root).unwrap(), &gems()).unwrap();
        found.affected.is_empty()
    }

    fn done(root: &Path) {
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn yes_removes_the_content_and_the_start_goes_on() {
        let (root, _) = gems_save("q-yes");
        let asked = Cell::new(0);
        run(&root, &configured(&root), MissingMods::Ask, Some(true), &asked).unwrap();
        assert_eq!(asked.get(), 1);
        assert!(clean(&root));
        assert!(!ContentList::read(&root.join(content::FILE)).unwrap().mods.contains_key("example_gems"));
        assert!(swap::backups_dir(&root).read_dir().unwrap().next().is_some(), "a backup was made");
        // the next start has nothing to ask
        run(&root, &configured(&root), MissingMods::Ask, None, &asked).unwrap();
        assert_eq!(asked.get(), 1);
        done(&root);
    }

    /// step9f.md, "Data lifecycle" (bug F10): the block stays, what was in it goes, and the question says how much.
    #[test]
    fn a_block_that_stopped_keeping_items_loses_them_after_a_yes() {
        use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
        crate::bootstrap::init_globals();
        let entity = |block: &str, x: u8, count: i32| {
            let (mut item, mut slot, mut nbt) = (NbtCompound::new(), NbtCompound::new(), NbtCompound::new());
            item.insert("id", "minecraft:diamond");
            item.insert("count", count);
            slot.insert("slot", "input");
            slot.insert("at", 0);
            slot.insert("item", item);
            nbt.insert("block", block);
            nbt.insert("slots", NbtTag::List(NbtList::Compound(vec![slot])));
            let mut bytes = Vec::new();
            nbt.write(&mut bytes);
            crate::chunk_saver::PersistentBlockEntity { x, y: 1, z: 9, entity_type: Some(super::super::kept::type_key()), nbt_data: bytes }
        };
        let mut chunk = crate::mods::weld_api::removal::tests::gems_chunk();
        chunk.block_entities = vec![entity("gems:crate", 3, 7), entity("gems:barrel", 4, 9)];
        let names = removal::Names { unkept: ["gems:crate".to_owned()].into(), ..removal::Names::default() };
        let mut found = std::collections::BTreeMap::new();
        removal::scan_chunk(&chunk, &names, &mut found);
        assert_eq!(found, [("gems:crate (items in it)".to_owned(), 7)].into());
        let states = chunk.block_states.len();
        convert::convert_chunk(&mut chunk, &names, 0).expect("something to remove");
        assert_eq!((chunk.block_entities.len(), chunk.block_entities[0].x, chunk.block_states.len()), (1, 4, states), "only that one");
        found.clear();
        removal::scan_chunk(&chunk, &names, &mut found);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn yes_keeps_the_removed_mods_saved_data() {
        use crate::mods::weld_api::saved::tests::{keys_in, write_data};
        let (root, _) = gems_save("q-yes-data");
        write_data(&root);
        let before = keys_in(&root);
        let asked = Cell::new(0);
        let questions = run_with(&root, &configured(&root), MissingMods::Ask, false, Some(Reply::Yes), &asked).unwrap();
        assert!(clean(&root));
        assert_eq!(keys_in(&root), before, "every entry kept");
        let (question, all) = &questions[0];
        assert!(*all && question.contains("all to also delete their saved data"), "{question}");
        done(&root);
    }

    #[test]
    fn all_and_remove_mod_data_delete_the_removed_mods_saved_data() {
        use crate::mods::weld_api::saved::tests::{keys_in, write_data};
        let gone = |root: &Path| {
            let keys = keys_in(root);
            assert!(!keys.is_empty() && keys.iter().all(|(k, _)| k.starts_with("other:")), "{keys:?}");
            let backups: Vec<_> = swap::backups_dir(root).read_dir().unwrap().filter_map(Result::ok).map(|e| e.file_name()).collect();
            assert!(backups.iter().any(|n| n.to_string_lossy().starts_with("weld-forgot-")), "{backups:?}");
        };
        let (root, _) = gems_save("q-all");
        write_data(&root);
        run_with(&root, &configured(&root), MissingMods::Ask, false, Some(Reply::All), &Cell::new(0)).unwrap();
        assert!(clean(&root));
        gone(&root);
        done(&root);

        // remove_mod_data with "ask": said in the question, `all` not offered
        let (root, _) = gems_save("q-ask-data");
        write_data(&root);
        let questions = run_with(&root, &configured(&root), MissingMods::Ask, true, Some(Reply::Yes), &Cell::new(0)).unwrap();
        assert!(!questions[0].1 && questions[0].0.contains("remove_mod_data is true"), "{questions:?}");
        gone(&root);
        done(&root);

        // with "remove": nobody asked
        let (root, _) = gems_save("q-remove-data");
        write_data(&root);
        let asked = Cell::new(0);
        run_with(&root, &configured(&root), MissingMods::Remove, true, None, &asked).unwrap();
        assert_eq!(asked.get(), 0);
        gone(&root);
        done(&root);
    }

    #[test]
    fn no_stops_and_changes_nothing() {
        let (root, file) = gems_save("q-no");
        let before = fs::read(&file).unwrap();
        let err = run(&root, &configured(&root), MissingMods::Ask, Some(false), &Cell::new(0)).unwrap_err();
        assert!(err.contains("nothing in the world was changed"), "{err}");
        assert_eq!(fs::read(&file).unwrap(), before);
        assert!(!convert::new_path(&file).exists() && !root.join(swap::MARK).exists());
        assert!(ContentList::read(&root.join(content::FILE)).unwrap().mods.contains_key("example_gems"));
        done(&root);
    }

    #[test]
    fn no_console_stops_with_the_question_in_the_log() {
        let (root, file) = gems_save("q-noconsole");
        let before = fs::read(&file).unwrap();
        assert!(run(&root, &configured(&root), MissingMods::Ask, None, &Cell::new(0)).is_err());
        assert_eq!(fs::read(&file).unwrap(), before);
        done(&root);
    }

    #[test]
    fn stop_and_remove_answer_ahead_of_time() {
        let (root, file) = gems_save("q-stop");
        let before = fs::read(&file).unwrap();
        let asked = Cell::new(0);
        let err = run(&root, &configured(&root), MissingMods::Stop, None, &asked).unwrap_err();
        assert!(err.contains("\"stop\"") && err.contains("example_gems"), "{err}");
        assert_eq!(fs::read(&file).unwrap(), before);
        run(&root, &configured(&root), MissingMods::Remove, None, &asked).unwrap();
        assert_eq!(asked.get(), 0, "never asked");
        assert!(clean(&root));
        done(&root);
    }

    #[test]
    fn a_lost_property_stops_before_any_question() {
        let (root, _) = gems_save("q-property");
        let mut now = now();
        let mut m = ModContent::default();
        m.blocks.insert("example_gems:ruby_ore".into(), BlockContent { looks_like: "minecraft:redstone_ore".into(), ..BlockContent::default() });
        m.items.insert("example_gems:ruby".into(), ItemContent { looks_like: "minecraft:emerald".into() });
        now.mods.insert("example_gems".into(), m.clone());
        let mut saved = ContentList::read(&root.join(content::FILE)).unwrap();
        saved.mods.get_mut("example_gems").unwrap().blocks.get_mut("example_gems:ruby_ore").unwrap().properties.insert("lit".into(), vec!["true".into()]);
        saved.write(&root.join(content::FILE)).unwrap();
        let asked = Cell::new(0);
        let err = start(&root, &configured(&root), &now, &Migrations::default(), MissingMods::Ask, false, &mut |_, _| {
            asked.set(1);
            Ok(Reply::Yes)
        }, &|| false)
        .unwrap_err();
        assert!(err.contains("lit"), "{err}");
        assert_eq!(asked.get(), 0);
        done(&root);
    }

    #[test]
    fn content_only_in_an_unconfigured_world_is_pending_then_converted_once_configured() {
        let (root, file) = gems_save("q-pending");
        let before = fs::read(&file).unwrap();
        let unconfigured = Worlds::with_unconfigured(&root, Vec::new()); // no configured world: overworld isn't loaded
        let asked = Cell::new(0);
        run(&root, &unconfigured, MissingMods::Ask, Some(true), &asked).unwrap();
        assert_eq!(asked.get(), 0, "nothing this server can convert: nothing to ask");
        assert_eq!(fs::read(&file).unwrap(), before, "not converted: its min_y is unknown");
        let list = ContentList::read(&root.join(content::FILE)).unwrap();
        assert_eq!(list.mods["example_gems"].pending, ["minecraft/worlds/overworld"]);
        // the next start: logged, not asked
        run(&root, &unconfigured, MissingMods::Ask, Some(true), &asked).unwrap();
        assert_eq!(asked.get(), 0);
        // configured again: asked, converted, and the names leave the list
        run(&root, &configured(&root), MissingMods::Ask, Some(true), &asked).unwrap();
        assert_eq!(asked.get(), 1);
        assert!(clean(&root));
        assert!(!ContentList::read(&root.join(content::FILE)).unwrap().mods.contains_key("example_gems"));
        done(&root);
    }

    #[test]
    fn names_with_nothing_left_in_the_world_leave_the_list_without_a_question() {
        let (root, file) = gems_save("q-empty");
        fs::remove_file(&file).unwrap();
        let asked = Cell::new(0);
        run(&root, &configured(&root), MissingMods::Ask, None, &asked).unwrap();
        assert_eq!(asked.get(), 0);
        assert!(!ContentList::read(&root.join(content::FILE)).unwrap().mods.contains_key("example_gems"));
        done(&root);
    }
}
