//! Removing mods from a world, step 7f-3 (design: `docs/design/removal.md` §1, §4, §6, §7): the lock, the space
//! check, and replacing the originals with their verified `.weld-new` files so that a crash at any point leaves a
//! world the next start can finish or undo.
//!
//! The order (§6): **mark** (`weld-removal.toml`, phase `backup`), **backup** (hard links where possible,
//! `RESTORE.txt` last), phase `swap`, **swap** (each new file's hash checked, then renamed over its original),
//! **finish** (the content list drops the names, then the mark goes). A mark found at start is resumed (§7).

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::content::{ContentList, Removed};
use super::convert::{self, Converted};

/// The save's lock file, held for the server's life.
pub const LOCK: &str = "weld.lock";
/// A removal in progress.
pub const MARK: &str = "weld-removal.toml";
/// In a backup folder: written last, so a backup without it is incomplete.
pub const RESTORE: &str = "RESTORE.txt";

// ---------------------------------------------------------------------------------------------------------
// The lock (§1): taken first, held to the exit; the OS releases it if the process dies.

/// A held lock on a save.
#[derive(Debug)]
pub struct SaveLock {
    _file: File,
}

/// Locks a save, or says who has it.
pub fn lock(save_root: &Path) -> Result<SaveLock, String> {
    fs::create_dir_all(save_root).map_err(|e| format!("can't create {}: {e}", save_root.display()))?;
    let path = save_root.join(LOCK);
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("can't open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(SaveLock { _file: file }),
        Err(fs::TryLockError::WouldBlock) => Err(format!(
            "Weld: another server (or a `weld steel world` tool) is using the save at {}. Stop it first; two \
             writers would damage the world.",
            save_root.display()
        )),
        Err(fs::TryLockError::Error(e)) => Err(format!("can't lock {}: {e}", path.display())),
    }
}

static HELD: Mutex<Option<SaveLock>> = Mutex::new(None);

/// Takes the save's lock for the rest of the process (the server's start). Taking it again is a no-op.
pub fn hold(save_root: &Path) -> Result<(), String> {
    let mut held = HELD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if held.is_none() {
        *held = Some(lock(save_root)?);
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------
// Synced writes (§6: as SteelMC does, `file_storage.rs:488-507`).

/// Writes a file through a temporary one: written, synced, renamed over the target, and on Unix the folder
/// synced, so a crash leaves the old file or the new one, never half of one.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".weld-tmp");
    let tmp = path.with_file_name(name);
    {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    sync_dir(path.parent())
}

/// Syncs a folder, so a rename in it survives a power cut (Unix; Windows has no folder handles for this).
pub fn sync_dir(dir: Option<&Path>) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(dir) = dir {
        File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn copy_synced(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::copy(from, to)?;
    sync_file(to)
}

/// Syncs a file already written (Windows flushes only through a handle that may write).
pub fn sync_file(path: &Path) -> io::Result<()> {
    fs::OpenOptions::new().write(true).open(path)?.sync_all()
}

fn hash_file(path: &Path) -> io::Result<String> {
    Ok(hex(&Sha256::digest(fs::read(path)?)))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------------------------------------
// Space (§4): checked per volume before anything is written.

/// A volume's identity: the drive or share on Windows, the device on Unix.
pub fn volume_of(path: &Path) -> io::Result<String> {
    let existing = path.ancestors().find(|p| p.exists()).unwrap_or(path);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Ok(fs::metadata(existing)?.dev().to_string())
    }
    #[cfg(not(unix))]
    {
        let full = fs::canonicalize(existing)?;
        Ok(match full.components().next() {
            Some(Component::Prefix(p)) => p.as_os_str().to_string_lossy().to_uppercase(),
            _ => String::new(),
        })
    }
}

/// What a removal needs on each volume, and what's free there.
#[derive(Debug, PartialEq, Eq)]
pub struct SpaceNeed {
    pub volume: String,
    /// A folder on it, for the message.
    pub at: PathBuf,
    pub needed: u64,
    pub free: u64,
}

/// Checks that each volume has room for the new files of the affected files on it, plus the backup copies
/// that can't be hard links (on the backup folder's volume). `free` reports a folder's free space (fs4 in the
/// server; a stand-in in tests).
pub fn check_space(
    save_root: &Path,
    affected: &[PathBuf],
    free: &dyn Fn(&Path) -> io::Result<u64>,
) -> Result<Vec<SpaceNeed>, String> {
    let backups = backups_dir(save_root);
    let backup_volume = volume_of(&backups).map_err(|e| e.to_string())?;
    let links = links_work(&backups);
    let mut needs: BTreeMap<String, (PathBuf, u64)> = BTreeMap::new();
    for file in affected {
        let size = fs::metadata(file).map_err(|e| format!("{}: {e}", file.display()))?.len();
        let volume = volume_of(file).map_err(|e| e.to_string())?;
        let dir = file.parent().unwrap_or(file).to_owned();
        let backup_copy = !(links && volume == backup_volume);
        needs.entry(volume.clone()).or_insert((dir, 0)).1 += size;
        if backup_copy {
            needs.entry(backup_volume.clone()).or_insert((backups.clone(), 0)).1 += size;
        }
    }
    let mut out = Vec::new();
    let mut short = Vec::new();
    for (volume, (at, needed)) in needs {
        let probe = at.ancestors().find(|p| p.exists()).unwrap_or(&at).to_owned();
        let free = free(&probe).map_err(|e| format!("can't read the free space at {}: {e}", probe.display()))?;
        if free < needed {
            short.push(format!("{} needs {} MB, {} MB free", at.display(), needed.div_ceil(1 << 20), free >> 20));
        }
        out.push(SpaceNeed { volume, at, needed, free });
    }
    if short.is_empty() {
        Ok(out)
    } else {
        Err(format!("Weld: not enough disk space to remove the content safely: {}", short.join("; ")))
    }
}

/// The server's free-space reader.
pub fn free_space(dir: &Path) -> io::Result<u64> {
    fs4::available_space(dir)
}

/// Whether hard links work in the backups folder's volume (a panel's mounted volume may not have them).
fn links_work(backups: &Path) -> bool {
    let Some(dir) = backups.ancestors().find(|p| p.is_dir()) else { return false };
    let probe = dir.join(format!(".weld-link-probe-{}", std::process::id()));
    let link = dir.join(format!(".weld-link-probe-{}-2", std::process::id()));
    let ok = fs::write(&probe, b"probe").is_ok() && fs::hard_link(&probe, &link).is_ok();
    let _ = fs::remove_file(&link);
    let _ = fs::remove_file(&probe);
    ok
}

// ---------------------------------------------------------------------------------------------------------
// The mark (§6.1).

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Backup,
    Swap,
    Restore,
}

/// One affected file: where it is, where its new version and its backup are, and the new version's hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pair {
    /// Relative to the save root where it's inside it, else absolute.
    pub original: String,
    /// Relative to the backup folder.
    pub backup: String,
    pub new_hash: String,
}

/// A removed mod's names, as the mark keeps them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkMod {
    pub id: String,
    pub missing: bool,
    #[serde(default)]
    pub blocks: Vec<String>,
    #[serde(default)]
    pub items: Vec<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub entries: super::content::Entries,
    /// Blocks that stay but stopped keeping things (not in `names`: they're registered, which isn't "installed again").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unkept: Vec<String>,
}

/// `weld-removal.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub phase: Phase,
    /// The backup folder (absolute).
    pub backup: String,
    pub mods: Vec<MarkMod>,
    /// Folders still holding the names (a damaged region): kept as pending in the content list (§1).
    #[serde(default)]
    pub pending: Vec<String>,
    pub pairs: Vec<Pair>,
}

impl Mark {
    /// Every name the removal takes out: a block or item as it is, anything else after its kind
    /// ("enchantment gems:swift"), since a sound may share a block's name.
    pub fn names(&self) -> impl Iterator<Item = String> {
        self.mods.iter().flat_map(|m| m.blocks.iter().chain(&m.items).cloned().chain(super::content::each(&m.entries).map(|(kind, n)| format!("{kind} {n}"))))
    }

    fn read(save_root: &Path) -> Result<Option<Self>, String> {
        let path = save_root.join(MARK);
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).map(Some).map_err(|e| format!("{} can't be read: {e}", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{} can't be read: {e}", path.display())),
        }
    }

    fn write(&self, save_root: &Path) -> Result<(), String> {
        let text = format!(
            "# A removal of mod content in progress (Weld). The next start finishes or undoes it; don't edit it.\n\
             # Restoring the backup by hand? Delete this file afterwards (see RESTORE.txt in the backup).\n\n{}",
            toml::to_string_pretty(self).map_err(|e| e.to_string())?
        );
        write_atomic(&save_root.join(MARK), text.as_bytes()).map_err(|e| format!("can't write the mark: {e}"))
    }

    fn set_phase(&mut self, save_root: &Path, phase: Phase) -> Result<(), String> {
        self.phase = phase;
        self.write(save_root)
    }
}

/// Where a path is kept in the mark: relative to the save root inside it, else absolute.
fn stored(save_root: &Path, path: &Path) -> String {
    path.strip_prefix(save_root).map_or_else(|_| path.to_string_lossy().into_owned(), |p| slashes(p))
}

fn slashes(p: &Path) -> String {
    p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/")
}

fn resolved(save_root: &Path, stored: &str) -> PathBuf {
    let p = Path::new(stored);
    if p.is_absolute() { p.to_owned() } else { save_root.join(p) }
}

/// Where an original goes in the backup: its path relative to the save root, or under `outside/` with its
/// drive (or root) as the first folder.
pub(crate) fn backup_name(save_root: &Path, path: &Path) -> String {
    if let Ok(rel) = path.strip_prefix(save_root) {
        return slashes(rel);
    }
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Prefix(p) => Some(p.as_os_str().to_string_lossy().replace([':', '\\', '?', '.'], "")),
            Component::RootDir => None,
            other => Some(other.as_os_str().to_string_lossy().into_owned()),
        })
        .filter(|s| !s.is_empty())
        .collect();
    format!("outside/{}", parts.join("/"))
}

/// A new folder name in [`backups_dir`]: `<prefix>-<time>`, numbered when that's taken.
pub(crate) fn fresh_backup(save_root: &Path, prefix: &str) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut backup = backups_dir(save_root).join(format!("{prefix}-{stamp}"));
    let mut n = 1;
    while backup.exists() {
        n += 1;
        backup = backups_dir(save_root).join(format!("{prefix}-{stamp}-{n}"));
    }
    backup
}

/// `<save root's parent>/backups`, as an absolute path (the save root is often relative, like `saves`).
#[must_use]
pub fn backups_dir(save_root: &Path) -> PathBuf {
    let root = std::path::absolute(save_root).unwrap_or_else(|_| save_root.to_owned());
    root.parent().unwrap_or(&root).join("backups")
}

// ---------------------------------------------------------------------------------------------------------
// Applying a removal (§6).

/// How long a swap retries a file something else holds (an indexer, a virus scanner, a panel's backup).
pub const SWAP_RETRY: Duration = Duration::from_mins(1);

/// What a finished removal did.
#[derive(Debug)]
pub struct Applied {
    pub backup: PathBuf,
    pub files: usize,
}

/// Replaces the originals with their verified new files: mark, backup, swap, finish. A failure after the mark
/// leaves it in place for the next start (§7).
pub fn apply(save_root: &Path, converted: &[Converted], removed: &Removed, pending: &[String], retry: Duration) -> Result<Applied, String> {
    let backup = fresh_backup(save_root, "weld-removed");
    let mut pairs = Vec::new();
    for c in converted {
        pairs.push(Pair {
            original: stored(save_root, &c.original),
            backup: backup_name(save_root, &c.original),
            new_hash: hash_file(&c.new).map_err(|e| format!("{}: {e}", c.new.display()))?,
        });
    }
    let mut mark = Mark {
        phase: Phase::Backup,
        backup: backup.to_string_lossy().into_owned(),
        mods: removed
            .mods
            .iter()
            .map(|(id, m)| MarkMod {
                id: id.clone(),
                missing: m.missing,
                blocks: m.blocks.iter().cloned().collect(),
                items: m.items.iter().cloned().collect(),
                entries: m.entries.clone(),
                unkept: m.unkept.iter().cloned().collect(),
            })
            .collect(),
        pending: pending.to_vec(),
        pairs,
    };
    mark.write(save_root)?;
    make_backup(save_root, &mark)?;
    mark.set_phase(save_root, Phase::Swap)?;
    swap_all(save_root, &mark, retry)?;
    finish(save_root, &mark)?;
    Ok(Applied { backup, files: converted.len() })
}

/// §6.2: each original into the backup folder (a hard link where the volume allows, else a synced copy), the
/// content list too, `RESTORE.txt` last.
fn make_backup(save_root: &Path, mark: &Mark) -> Result<(), String> {
    let backup = Path::new(&mark.backup);
    let mut files: Vec<(PathBuf, PathBuf)> =
        mark.pairs.iter().map(|p| (resolved(save_root, &p.original), backup.join(&p.backup))).collect();
    let list = save_root.join(super::content::FILE);
    if list.exists() {
        files.push((list, backup.join(super::content::FILE)));
    }
    for (from, to) in files {
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
        }
        if fs::hard_link(&from, &to).is_err() {
            copy_synced(&from, &to).map_err(|e| format!("can't back up {}: {e}", from.display()))?;
        }
    }
    let text = format!(
        "This folder is a backup Weld made before removing mod content from the world.\n\
         Removed: {}\n\n\
         To undo the removal by hand:\n\
         1. Stop the server.\n\
         2. Copy everything in this folder (except this file and the `outside` folder) back over the save at\n   {}\n\
         3. Copy the files under `outside/` back to their places (the first folder is the drive).\n\
         4. Delete {} if it's there.\n\n\
         The backup is kept until you delete it.\n",
        mark.names().collect::<Vec<_>>().join(", "),
        save_root.display(),
        save_root.join(MARK).display()
    );
    write_atomic(&backup.join(RESTORE), text.as_bytes()).map_err(|e| format!("can't write {RESTORE}: {e}"))
}

/// §6.4: each new file, hash checked, renamed over its original; pairs already swapped (the original has the
/// new hash) are skipped, so a resume can run it again.
fn swap_all(save_root: &Path, mark: &Mark, retry: Duration) -> Result<(), String> {
    for pair in &mark.pairs {
        let original = resolved(save_root, &pair.original);
        if hash_file(&original).is_ok_and(|h| h == pair.new_hash) {
            continue;
        }
        let new = convert::new_path(&original);
        match hash_file(&new) {
            Ok(h) if h == pair.new_hash => {}
            Ok(_) => return Err(format!("Weld: {} changed after it was verified; the removal stopped.", new.display())),
            Err(e) => return Err(format!("Weld: {} is missing or unreadable ({e}); the removal stopped.", new.display())),
        }
        rename_retrying(&new, &original, retry)?;
        sync_dir(original.parent()).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn rename_retrying(from: &Path, to: &Path, retry: Duration) -> Result<(), String> {
    let started = Instant::now();
    let mut wait = Duration::from_millis(50);
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if started.elapsed() >= retry => {
                return Err(format!(
                    "Weld: can't replace {} ({e}); something else has it open (an indexer, a virus scanner, a \
                     backup). The removal resumes at the next start.",
                    to.display()
                ));
            }
            Err(_) => {
                std::thread::sleep(wait);
                wait = (wait * 2).min(Duration::from_secs(2));
            }
        }
    }
}

/// §6.5: the content list drops the names (pending ones are kept with their folders), then the mark goes.
fn finish(save_root: &Path, mark: &Mark) -> Result<(), String> {
    let path = save_root.join(super::content::FILE);
    let mut list = ContentList::read(&path)?;
    list.drop_removed(&mark.mods, &mark.pending);
    list.write(&path)?;
    fs::remove_file(save_root.join(MARK)).map_err(|e| format!("can't delete the mark: {e}"))?;
    sync_dir(Some(save_root)).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------------------------------------
// Resuming (§7).

/// What the start found and did.
#[derive(Debug, PartialEq, Eq)]
pub enum Resume {
    /// No removal was in progress (leftover `.weld-new` files were deleted).
    Nothing { leftovers: usize },
    /// A crash during the backup: nothing had been replaced; it was cleaned up, the start begins again.
    StartedOver,
    /// The swaps were finished.
    Finished { backup: PathBuf },
    /// The removal was undone: the originals are back.
    Restored,
    /// A removed name is registered again: the admin decides (finish the removal, or keep it and restore).
    NeedsAnswer { names: Vec<String> },
}

/// Resumes a removal a start found, before anything else. `registered` says whether a name is this server's
/// content now; `keep` is the admin's answer when one is needed (`Some(true)`: keep the mod, restore).
/// `leftover_dirs` are where `.weld-new` files may be (without a mark, they're deleted).
pub fn resume(
    save_root: &Path,
    leftover_dirs: &[PathBuf],
    registered: &dyn Fn(&str) -> bool,
    keep: Option<bool>,
    retry: Duration,
) -> Result<Resume, String> {
    let Some(mut mark) = Mark::read(save_root)? else {
        return Ok(Resume::Nothing { leftovers: delete_leftovers(leftover_dirs) });
    };
    match mark.phase {
        Phase::Backup => {
            discard(save_root, &mark)?;
            Ok(Resume::StartedOver)
        }
        Phase::Restore => {
            restore(save_root, &mark)?;
            Ok(Resume::Restored)
        }
        Phase::Swap => {
            let back: Vec<String> = mark.names().filter(|n| registered(n)).collect();
            match (back.is_empty(), keep) {
                (false, None) => Ok(Resume::NeedsAnswer { names: back }),
                (false, Some(true)) => {
                    mark.set_phase(save_root, Phase::Restore)?;
                    restore(save_root, &mark)?;
                    Ok(Resume::Restored)
                }
                _ => {
                    swap_all(save_root, &mark, retry)?;
                    finish(save_root, &mark)?;
                    Ok(Resume::Finished { backup: PathBuf::from(&mark.backup) })
                }
            }
        }
    }
}

/// Deletes `.weld-new` files (and Weld's temporary files) left by a crash before any mark existed.
pub fn delete_leftovers(dirs: &[PathBuf]) -> usize {
    let mut n = 0;
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else { continue };
        for path in entries.filter_map(Result::ok).map(|e| e.path()) {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
            if (ext == convert::NEW || ext == "weld-tmp") && fs::remove_file(&path).is_ok() {
                n += 1;
            }
        }
    }
    n
}

/// A backup phase that didn't finish: its backup, new files and mark go; nothing had been replaced.
fn discard(save_root: &Path, mark: &Mark) -> Result<(), String> {
    remove_backup(save_root, mark)?;
    for pair in &mark.pairs {
        let _ = fs::remove_file(convert::new_path(&resolved(save_root, &pair.original)));
    }
    fs::remove_file(save_root.join(MARK)).map_err(|e| format!("can't delete the mark: {e}"))
}

/// Deletes a mark's backup folder, only if it's one of Weld's (under `backups/`, named `weld-removed-…`).
fn remove_backup(save_root: &Path, mark: &Mark) -> Result<(), String> {
    let backup = Path::new(&mark.backup);
    let ours = backup.parent() == Some(backups_dir(save_root).as_path())
        && backup.file_name().is_some_and(|n| n.to_string_lossy().starts_with("weld-removed-"));
    if !ours {
        return Err(format!("the mark names a backup folder Weld didn't make: {}", backup.display()));
    }
    match fs::remove_dir_all(backup) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(format!("can't delete {}: {e}", backup.display())),
        _ => Ok(()),
    }
}

/// "Keep it": every original comes back from the backup (through a temporary file renamed over it, so a
/// hard-linked original is never copied onto itself), the content list too; then the new files, the backup
/// and the mark go.
fn restore(save_root: &Path, mark: &Mark) -> Result<(), String> {
    let backup = Path::new(&mark.backup);
    let mut files: Vec<(PathBuf, PathBuf)> =
        mark.pairs.iter().map(|p| (backup.join(&p.backup), resolved(save_root, &p.original))).collect();
    files.push((backup.join(super::content::FILE), save_root.join(super::content::FILE)));
    for (from, to) in files {
        if !from.exists() {
            if to.file_name() == Some(std::ffi::OsStr::new(super::content::FILE)) {
                continue; // the save had no content list before
            }
            return Err(format!("the backup is missing {}; restore by hand (see {RESTORE})", from.display()));
        }
        if hash_file(&to).ok() == hash_file(&from).ok() {
            continue; // never swapped (or already restored)
        }
        let bytes = fs::read(&from).map_err(|e| format!("{}: {e}", from.display()))?;
        write_atomic(&to, &bytes).map_err(|e| format!("can't restore {}: {e}", to.display()))?;
    }
    for pair in &mark.pairs {
        let _ = fs::remove_file(convert::new_path(&resolved(save_root, &pair.original)));
    }
    remove_backup(save_root, mark)?;
    fs::remove_file(save_root.join(MARK)).map_err(|e| format!("can't delete the mark: {e}"))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::mods::weld_api::content::{ItemContent, ModContent, RemovedMod};
    use crate::mods::weld_api::removal::FileKind;
    use crate::mods::weld_api::removal::tests::temp_save;

    const RETRY: Duration = Duration::from_millis(200);

    /// A save with two affected files (a region and a player file), each with its verified `.weld-new`, and a
    /// content list naming the removed mod `gems`.
    struct Fixture {
        root: PathBuf,
        converted: Vec<Converted>,
        removed: Removed,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = temp_save(name).join("saves");
            let region = root.join("minecraft/worlds/overworld/region/r.0.0.srg");
            let player = root.join("minecraft/players/data/0000");
            let mut converted = Vec::new();
            for (file, kind) in [(&region, FileKind::Region), (&player, FileKind::PlayerData)] {
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, format!("old {}", file.display())).unwrap();
                let new = convert::new_path(file);
                fs::write(&new, format!("new {}", file.display())).unwrap();
                converted.push(Converted { original: file.clone(), new, kind, removed: BTreeMap::new(), notes: Vec::new() });
            }
            let mut list = ContentList::default();
            let mut gems = ModContent::default();
            gems.items.insert("gems:ruby".into(), ItemContent { looks_like: "minecraft:emerald".into() });
            list.mods.insert("gems".into(), gems);
            list.mods.insert("kept".into(), ModContent::default());
            list.write(&root.join(super::super::content::FILE)).unwrap();
            let mut removed = Removed::default();
            removed.mods.insert(
                "gems".into(),
                RemovedMod { missing: true, items: BTreeSet::from(["gems:ruby".to_owned()]), ..RemovedMod::default() },
            );
            Self { root, converted, removed }
        }

        fn old(&self, i: usize) -> String {
            format!("old {}", self.converted[i].original.display())
        }

        fn new_text(&self, i: usize) -> String {
            format!("new {}", self.converted[i].original.display())
        }

        fn read(&self, i: usize) -> String {
            fs::read_to_string(&self.converted[i].original).unwrap()
        }

        fn list(&self) -> ContentList {
            ContentList::read(&self.root.join(super::super::content::FILE)).unwrap()
        }

        fn mark(&self) -> Option<Mark> {
            Mark::read(&self.root).unwrap()
        }

        /// The steps of `apply` up to (not including) the swap: mark, backup, phase swap.
        fn until_swap(&self) -> Mark {
            let backup = backups_dir(&self.root).join("weld-removed-test");
            let mut mark = Mark {
                phase: Phase::Backup,
                backup: backup.to_string_lossy().into_owned(),
                mods: vec![MarkMod { id: "gems".into(), missing: true, blocks: Vec::new(), items: vec!["gems:ruby".into()], entries: Default::default(), unkept: Vec::new() }],
                pending: Vec::new(),
                pairs: self
                    .converted
                    .iter()
                    .map(|c| Pair {
                        original: stored(&self.root, &c.original),
                        backup: backup_name(&self.root, &c.original),
                        new_hash: hash_file(&c.new).unwrap(),
                    })
                    .collect(),
            };
            mark.write(&self.root).unwrap();
            make_backup(&self.root, &mark).unwrap();
            mark.set_phase(&self.root, Phase::Swap).unwrap();
            mark
        }

        fn resume(&self, registered: bool, keep: Option<bool>) -> Result<Resume, String> {
            resume(&self.root, &self.dirs(), &|_| registered, keep, RETRY)
        }

        fn dirs(&self) -> Vec<PathBuf> {
            self.converted.iter().map(|c| c.original.parent().unwrap().to_owned()).collect()
        }

        fn backup_exists(&self) -> bool {
            backups_dir(&self.root).join("weld-removed-test").exists()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.root.parent().unwrap());
        }
    }

    #[test]
    fn a_second_lock_on_the_same_save_is_refused() {
        let root = temp_save("lock");
        let first = lock(&root).unwrap();
        let err = lock(&root).unwrap_err();
        assert!(err.contains("another server"), "{err}");
        drop(first);
        assert!(lock(&root).is_ok(), "released with its holder");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_removal_replaces_the_files_backs_them_up_and_drops_the_names() {
        let f = Fixture::new("apply");
        let applied = apply(&f.root, &f.converted, &f.removed, &[], RETRY).unwrap();
        assert_eq!((f.read(0), f.read(1)), (f.new_text(0), f.new_text(1)));
        assert!(f.converted.iter().all(|c| !c.new.exists()), "the new files were renamed into place");
        assert!(f.mark().is_none());
        assert!(!f.list().mods.contains_key("gems") && f.list().mods.contains_key("kept"));
        // the backup: the originals in their places, the old content list, RESTORE.txt
        let b = &applied.backup;
        assert!(b.starts_with(backups_dir(&f.root)));
        assert_eq!(fs::read_to_string(b.join("minecraft/worlds/overworld/region/r.0.0.srg")).unwrap(), f.old(0));
        assert_eq!(fs::read_to_string(b.join("minecraft/players/data/0000")).unwrap(), f.old(1));
        let old_list: ContentList = toml::from_str(&fs::read_to_string(b.join(super::super::content::FILE)).unwrap()).unwrap();
        assert!(old_list.mods.contains_key("gems"));
        assert!(fs::read_to_string(b.join(RESTORE)).unwrap().contains("gems:ruby"));
    }

    #[test]
    fn a_crash_while_backing_up_starts_over_with_the_originals_intact() {
        let f = Fixture::new("crash-backup");
        let mut mark = f.until_swap();
        mark.set_phase(&f.root, Phase::Backup).unwrap(); // as if the crash came before RESTORE.txt
        fs::remove_file(Path::new(&mark.backup).join(RESTORE)).unwrap();
        assert_eq!(f.resume(false, None).unwrap(), Resume::StartedOver);
        assert_eq!((f.read(0), f.read(1)), (f.old(0), f.old(1)));
        assert!(!f.backup_exists() && f.mark().is_none());
        assert!(f.converted.iter().all(|c| !c.new.exists()));
        assert!(f.list().mods.contains_key("gems"), "the list is untouched: the next start asks again");
    }

    #[test]
    fn a_crash_mid_swap_is_finished_by_the_next_start() {
        let f = Fixture::new("crash-swap");
        f.until_swap();
        fs::rename(&f.converted[0].new, &f.converted[0].original).unwrap(); // one of two swapped, then the crash
        let Resume::Finished { backup } = f.resume(false, None).unwrap() else { panic!() };
        assert_eq!((f.read(0), f.read(1)), (f.new_text(0), f.new_text(1)));
        assert!(!f.list().mods.contains_key("gems") && f.mark().is_none());
        assert_eq!(fs::read_to_string(backup.join("minecraft/players/data/0000")).unwrap(), f.old(1), "the first backup is kept");
    }

    #[test]
    fn a_crash_after_the_swaps_but_before_the_list_finishes_the_list() {
        let f = Fixture::new("crash-list");
        let mark = f.until_swap();
        swap_all(&f.root, &mark, RETRY).unwrap();
        assert!(f.list().mods.contains_key("gems"), "the list only changes after every swap");
        assert!(matches!(f.resume(false, None).unwrap(), Resume::Finished { .. }));
        assert!(!f.list().mods.contains_key("gems"));
    }

    #[test]
    fn a_re_added_mod_asks_and_no_restores_every_original() {
        let f = Fixture::new("readded");
        f.until_swap();
        fs::rename(&f.converted[0].new, &f.converted[0].original).unwrap(); // one swapped, one still hard-linked
        assert_eq!(f.resume(true, None).unwrap(), Resume::NeedsAnswer { names: vec!["gems:ruby".into()] });
        assert!(f.mark().is_some(), "nothing changes until the admin answers");
        assert_eq!(f.resume(true, Some(true)).unwrap(), Resume::Restored);
        assert_eq!((f.read(0), f.read(1)), (f.old(0), f.old(1)), "the unswapped (linked) original isn't emptied");
        assert!(!f.backup_exists() && f.mark().is_none());
        assert!(f.converted.iter().all(|c| !c.new.exists()));
        assert!(f.list().mods.contains_key("gems"));
    }

    #[test]
    fn a_re_added_mod_answered_yes_finishes_the_removal() {
        let f = Fixture::new("readded-yes");
        f.until_swap();
        assert!(matches!(f.resume(true, Some(false)).unwrap(), Resume::Finished { .. }));
        assert_eq!(f.read(1), f.new_text(1));
    }

    #[test]
    fn a_crash_during_a_restore_finishes_the_restore() {
        let f = Fixture::new("crash-restore");
        let mut mark = f.until_swap();
        swap_all(&f.root, &mark, RETRY).unwrap();
        mark.set_phase(&f.root, Phase::Restore).unwrap();
        fs::write(&f.converted[0].original, f.old(0)).unwrap(); // the first restored, then the crash
        // even with the mod gone again and no answer, a restore is only ever finished
        assert_eq!(f.resume(false, None).unwrap(), Resume::Restored);
        assert_eq!((f.read(0), f.read(1)), (f.old(0), f.old(1)));
        assert!(f.list().mods.contains_key("gems"), "restored files aren't counted as swapped");
    }

    #[test]
    fn a_new_file_changed_after_verification_stops_the_resume() {
        let f = Fixture::new("tampered");
        f.until_swap();
        fs::write(&f.converted[1].new, "tampered").unwrap();
        let err = f.resume(false, None).unwrap_err();
        assert!(err.contains("changed after it was verified") && err.contains("0000.weld-new"), "{err}");
        assert!(f.mark().is_some(), "the mark stays");
        assert_eq!(f.read(1), f.old(1));
    }

    #[test]
    fn leftover_new_files_without_a_mark_are_deleted() {
        let f = Fixture::new("leftovers");
        assert_eq!(f.resume(false, None).unwrap(), Resume::Nothing { leftovers: 2 });
        assert!(f.converted.iter().all(|c| !c.new.exists()));
        assert_eq!((f.read(0), f.read(1)), (f.old(0), f.old(1)));
    }

    #[test]
    fn too_little_space_stops_before_anything_is_written() {
        let f = Fixture::new("space");
        let files: Vec<PathBuf> = f.converted.iter().map(|c| c.original.clone()).collect();
        let err = check_space(&f.root, &files, &|_| Ok(10)).unwrap_err();
        assert!(err.contains("not enough disk space"), "{err}");
        let needs = check_space(&f.root, &files, &|_| Ok(u64::MAX)).unwrap();
        let needed: u64 = needs.iter().map(|n| n.needed).sum();
        let size: u64 = files.iter().map(|p| fs::metadata(p).unwrap().len()).sum();
        assert!(needed >= size, "at least the new files: {needs:?}");
        assert!(check_space(&f.root, &files, &free_space).is_ok(), "the real disk has room for a few bytes");
    }

    #[test]
    fn files_outside_the_save_are_kept_absolute_and_backed_up_under_outside() {
        let root = Path::new(if cfg!(windows) { "C:\\srv\\saves" } else { "/srv/saves" });
        let inside = root.join("minecraft").join("players");
        assert_eq!(stored(root, &inside), "minecraft/players");
        let elsewhere = Path::new(if cfg!(windows) { "D:\\worlds\\nether\\region\\r.0.0.srg" } else { "/mnt/worlds/nether/region/r.0.0.srg" });
        assert_eq!(stored(root, elsewhere), elsewhere.to_string_lossy());
        let name = backup_name(root, elsewhere);
        let expected = if cfg!(windows) { "outside/D/worlds/nether/region/r.0.0.srg" } else { "outside/mnt/worlds/nether/region/r.0.0.srg" };
        assert_eq!(name, expected);
    }

    #[test]
    fn pending_folders_keep_the_names_listed() {
        let f = Fixture::new("pending");
        let mut list = f.list();
        let mods = vec![MarkMod { id: "gems".into(), missing: true, blocks: Vec::new(), items: vec!["gems:ruby".into()], entries: Default::default(), unkept: Vec::new() }];
        list.drop_removed(&mods, &["minecraft/worlds/overworld/region/r.5.5.srg".into()]);
        assert_eq!(list.mods["gems"].pending, ["minecraft/worlds/overworld/region/r.5.5.srg"]);
        assert!(list.mods["gems"].items.contains_key("gems:ruby"));
        list.drop_removed(&mods, &[]);
        assert!(!list.mods.contains_key("gems"), "a later removal with nothing pending takes it out");
    }

    #[test]
    fn a_backup_copy_is_synced() {
        let root = temp_save("copy");
        fs::write(root.join("a"), b"data").unwrap();
        copy_synced(&root.join("a"), &root.join("sub/b")).unwrap();
        assert_eq!(fs::read(root.join("sub/b")).unwrap(), b"data");
        let _ = fs::remove_dir_all(root);
    }

    /// The whole way on a real save: scan, space, convert and verify, then apply; a second scan finds nothing.
    #[test]
    fn scan_convert_and_apply_leave_nothing_removed() {
        use crate::mods::weld_api::removal::{self, Names, default_region_dirs, scan};
        crate::bootstrap::init_globals();
        let root = temp_save("whole");
        removal::tests::write_gems_world(&root);
        let names = removal::tests::gems();
        let found = scan(&root, &default_region_dirs(&root).unwrap(), &names).unwrap();
        let files: Vec<PathBuf> = found.affected.iter().map(|a| a.path.clone()).collect();
        check_space(&root, &files, &free_space).unwrap();
        let worlds = [convert::WorldDir { region: root.join("minecraft/worlds/overworld/region"), min_y: 0 }];
        let converted = convert::convert_all(&found, &worlds, &names).unwrap_or_else(|e| panic!("{e:?}"));
        let mut removed = Removed::default();
        removed.mods.insert(
            "example_gems".into(),
            RemovedMod {
                missing: true,
                blocks: names.blocks.iter().cloned().collect(),
                items: names.items.iter().cloned().collect(),
                ..RemovedMod::default()
            },
        );
        let applied = apply(&root, &converted, &removed, &[], RETRY).unwrap();
        assert_eq!(applied.files, 1);
        let again = scan(&root, &default_region_dirs(&root).unwrap(), &Names::of(&removed)).unwrap();
        assert!(again.affected.is_empty(), "{:?}", again.affected);
        let _ = fs::remove_dir_all(root.parent().unwrap().join("backups"));
        let _ = fs::remove_dir_all(root);
    }

    /// Windows: a file another program holds without delete sharing can't be replaced; the swap retries, then
    /// stops naming it, and the mark stays for the next start.
    #[cfg(windows)]
    #[test]
    fn a_held_file_stops_the_swap_clearly() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let f = Fixture::new("held");
        f.until_swap();
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(&f.converted[1].original).unwrap();
        let err = f.resume(false, None).unwrap_err();
        assert!(err.contains("something else has it open") && err.contains("0000"), "{err}");
        assert!(f.mark().is_some());
        drop(held);
        assert!(matches!(f.resume(false, None).unwrap(), Resume::Finished { .. }), "the next start finishes it");
    }
}
