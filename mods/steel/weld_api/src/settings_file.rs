//! Mods' settings on the server's side (design: docs/design/step9e.md): `reg.setting(..)`, the files in
//! `config/weld/<mod>.toml`, and their mistakes. A mod says its settings once; Weld makes the file (each setting under
//! its help and limits), reads it while the mod registers, and stops the start with a list of every mistake.
//!
//! Registering only reads. New files, and settings an existing file lacks, are written from `weld_api`'s `init`
//! (`write_files`), so tests and the world tools never make one. The file is edited, not rewritten (`toml_edit`): the
//! admin's comments, order and other keys stay.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::Value;
use toml_edit::{Document, DocumentMut, Item, Key, Table, TableLike};

use super::Registrar;
use super::companion::Own;
use super::settings_live::LIVE;
use super::events_ii::{ServerEvent, ServerHandler};
use super::hooks::Hook;
pub use super::setting::{Bounds, Number, Setting, SettingValue};
use super::setting::{self, Check, Keep, Kept};

const MAX_FILE_BYTES: u64 = 1 << 20;
const MAX_NAME: usize = 64;
/// A synced setting's value goes to players in one message (`messages::MAX_BODY`).
const MAX_SYNCED: usize = 30_000;

/// What a mod says about a setting; its value is the mod's business (`setting::Keep`).
#[derive(Debug, Clone, Default)]
pub struct Spec {
    pub name: String,
    /// JSON text; `null` when the mod's default can't be written down (it reports why itself).
    pub default: String,
    pub help: String,
    pub range: Option<Bounds>,
    pub one_of: Vec<String>,
    /// Sent to the mod's client part, for every player who has it.
    pub synced: bool,
    pub needs_restart: bool,
    /// Runs after a change.
    pub(crate) on_change: Option<Hook<ServerHandler>>,
}

/// A declared setting.
#[derive(Clone)]
pub(crate) struct Declared {
    pub(crate) spec: Spec,
    pub(crate) default: Value,
    /// The file's value (JSON) as last accepted, if it has one; `line` is where.
    pub(crate) from_file: Option<Value>,
    pub(crate) line: Option<usize>,
    /// The value in use, as the mod read it (JSON text).
    pub(crate) value: String,
    /// Read while the mod registered: a change waits for the next start.
    pub(crate) at_start: bool,
    /// The value the next start will have, when that isn't the one in use (JSON text).
    pub(crate) next: Option<String>,
    /// A woven mod's value; a package keeps its own.
    pub(crate) keep: Option<Arc<dyn Keep>>,
}

impl Declared {
    /// Whether a change waits for the next start.
    pub(crate) const fn waits(&self) -> bool {
        self.at_start || self.spec.needs_restart
    }
    /// The file's value as last accepted, or the default.
    pub(crate) fn accepted(&self) -> &Value {
        self.from_file.as_ref().unwrap_or(&self.default)
    }
}

impl std::fmt::Debug for Declared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Declared").field("spec", &self.spec).field("value", &self.value).field("at_start", &self.at_start).finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub(crate) enum File {
    /// Not looked at yet (read when the mod declares its first setting).
    Unread,
    Missing,
    /// Can't be read (the error is in the list): every setting has its default.
    Broken,
    Read(Document<String>),
}

/// One mod's settings and file.
#[derive(Debug)]
pub struct ModSettings {
    pub(crate) owner: &'static str,
    /// `None`: no files (SteelMC's own tests), only defaults.
    pub(crate) path: Option<PathBuf>,
    pub(crate) file: File,
    pub(crate) declared: Vec<Declared>,
    /// Weld's own settings: its hooks read them all at once, and no mod is asked about them.
    pub(crate) own: Option<Own>,
    errors: Vec<String>,
}

/// Every mod's settings while they register (`Registrar::settings`).
#[derive(Debug, Default)]
pub(crate) struct Settings {
    dir: Option<PathBuf>,
    mods: Vec<ModSettings>,
    /// The late pass has begun: too late to declare one.
    pub(crate) late: bool,
}

/// Set by a world tool that only needs the installed mods' names: mistakes in the files are warnings.
static MISTAKES_ARE_WARNINGS: AtomicBool = AtomicBool::new(false);

pub(crate) fn mistakes_are_warnings() {
    MISTAKES_ARE_WARNINGS.store(true, Ordering::Relaxed);
}

/// Where the files are: `WELD_CONFIG_DIR`, else `config/weld` in the server folder. SteelMC's own tests run in its
/// crate folders, so there it's only the former.
fn files_dir() -> Option<PathBuf> {
    match std::env::var_os("WELD_CONFIG_DIR") {
        Some(dir) => Some(dir.into()),
        None if cfg!(test) => None,
        None => Some("config/weld".into()),
    }
}

impl Settings {
    pub(crate) fn new() -> Self {
        Self::in_dir(files_dir())
    }

    pub(crate) fn in_dir(dir: Option<PathBuf>) -> Self {
        Self { dir, mods: Vec::new(), late: false }
    }

    pub(crate) fn of(&mut self, owner: &'static str) -> &mut ModSettings {
        let at = self.mods.iter().position(|m| m.owner == owner).unwrap_or_else(|| {
            let path = self.dir.as_ref().map(|d| d.join(format!("{owner}.toml")));
            self.mods.push(ModSettings { owner, path, file: File::Unread, declared: Vec::new(), own: None, errors: Vec::new() });
            self.mods.len() - 1
        });
        &mut self.mods[at]
    }

    /// Every mistake, after all mods registered; none when they're only warnings (then they're printed).
    pub(crate) fn mistakes(&mut self) -> Vec<String> {
        let all: Vec<String> =
            self.mods.iter_mut().flat_map(|m| std::mem::take(&mut m.errors).into_iter().map(|e| format!("mod `{}`: {e}", m.owner))).collect();
        if MISTAKES_ARE_WARNINGS.load(Ordering::Relaxed) {
            for e in &all {
                eprintln!("weld world: warning: {e}");
            }
            return Vec::new();
        }
        all
    }

    /// Registration ended without mistakes: these are the server's settings.
    pub(crate) fn publish(self) {
        *super::lock(&LIVE.mods) = self.finished();
    }

    pub(crate) fn finished(mut self) -> Vec<ModSettings> {
        self.mods.retain(|m| !m.declared.is_empty());
        for d in self.mods.iter_mut().flat_map(|m| &mut m.declared) {
            d.at_start |= d.keep.as_ref().is_some_and(|k| k.read_at_start());
        }
        self.mods
    }

    #[cfg(test)]
    pub(crate) fn mods(&self) -> &[ModSettings] {
        &self.mods
    }
}

/// From `weld_api`'s `init`, as the server starts: makes the missing files, adds the settings the others lack, and
/// warns about keys no setting has.
pub(crate) fn write_files() {
    for m in super::lock(&LIVE.mods).iter() {
        for warning in m.unknown_keys() {
            log::warn!("[Weld API] {warning}");
        }
        match m.write_missing() {
            Ok(None) => {}
            Ok(Some(what)) => log::info!("[Weld API] {what}"),
            Err(e) => log::warn!("[Weld API] {e}"),
        }
    }
}

/// The text of a settings file: UTF-8, at most 1 MiB; `None` if there's none.
pub(crate) fn read_file(path: &Path) -> Result<Option<String>, String> {
    let bytes = match std::fs::metadata(path) {
        Ok(m) if m.len() > MAX_FILE_BYTES => return Err(format!("{} is larger than 1 MiB", shown_path(path))),
        Ok(_) => std::fs::read(path),
        Err(e) => Err(e),
    };
    match bytes {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| format!("{} is not UTF-8 text", shown_path(path))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("couldn't read {}: {e}", shown_path(path))),
    }
}

/// A path with `/` on Windows too: `config/weld` is joined with the file's name.
pub(crate) fn shown_path(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// Notepad's byte order mark.
const BOM: char = '\u{feff}';

fn line_of(text: &str, at: usize) -> usize {
    1 + text.as_bytes().iter().take(at).filter(|b| **b == b'\n').count()
}

pub(crate) fn parse(path: &Path, text: &str) -> Result<Document<String>, String> {
    let text = text.trim_start_matches(BOM).to_owned();
    Document::parse(text.clone()).map_err(|e| {
        let line = e.span().map(|s| format!(", line {}", line_of(&text, s.start))).unwrap_or_default();
        format!("{}{line} isn't valid TOML: {}", shown_path(path), e.message().trim().replace('\n', ", "))
    })
}

/// What a file has at a setting's name.
pub(crate) enum Found {
    Nothing,
    Value { value: Value, line: Option<usize>, written: String },
}

pub(crate) fn find(doc: &Document<String>, name: &str) -> Result<Found, (Option<usize>, String)> {
    let mut table: &dyn TableLike = doc.as_table();
    let mut parts = name.split('.').peekable();
    while let Some(part) = parts.next() {
        let Some((key, item)) = table.get_key_value(part) else { return Ok(Found::Nothing) };
        let line = key.span().or_else(|| item.span()).map(|s| line_of(doc.raw(), s.start));
        if parts.peek().is_none() {
            let value = to_json(item).map_err(|e| (line, format!("`{name}` {e}")))?;
            let written = item.span().and_then(|s| doc.raw().get(s)).unwrap_or_default().lines().next().unwrap_or_default().to_owned();
            return Ok(Found::Value { value, line, written });
        }
        table = item.as_table_like().ok_or_else(|| (line, format!("`{part}` must be a table (`[{part}]`)")))?;
    }
    Ok(Found::Nothing)
}

/// A TOML value as JSON; what JSON lacks is refused by name.
pub(crate) fn to_json(item: &Item) -> Result<Value, String> {
    fn table(t: &dyn TableLike) -> Result<Value, String> {
        t.iter().map(|(k, v)| Ok((k.to_owned(), to_json(v)?))).collect::<Result<serde_json::Map<_, _>, String>>().map(Value::Object)
    }
    fn value(v: &toml_edit::Value) -> Result<Value, String> {
        Ok(match v {
            toml_edit::Value::String(s) => Value::String(s.value().clone()),
            toml_edit::Value::Integer(i) => (*i.value()).into(),
            toml_edit::Value::Float(f) => {
                Value::Number(serde_json::Number::from_f64(*f.value()).ok_or("can't be `inf` or `nan`")?)
            }
            toml_edit::Value::Boolean(b) => Value::Bool(*b.value()),
            toml_edit::Value::Datetime(_) => return Err("can't be a date or time without quotes".into()),
            toml_edit::Value::Array(a) => Value::Array(a.iter().map(value).collect::<Result<_, _>>()?),
            toml_edit::Value::InlineTable(t) => table(t)?,
        })
    }
    match item {
        Item::None => Err("has no value".into()),
        Item::Value(v) => value(v),
        Item::Table(t) => table(t),
        Item::ArrayOfTables(a) => Ok(Value::Array(a.iter().map(|t| table(t)).collect::<Result<_, _>>()?)),
    }
}

/// A JSON value as TOML, to write a default.
fn to_toml(value: &Value) -> Result<toml_edit::Value, String> {
    Ok(match value {
        Value::Null => return Err("nothing (null)".into()),
        Value::Bool(b) => (*b).into(),
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => i.into(),
            (None, Some(f)) if n.is_f64() => f.into(),
            _ => return Err(format!("{n}, a number too big for a settings file")),
        },
        Value::String(s) => s.as_str().into(),
        Value::Array(list) => toml_edit::Value::Array(list.iter().map(to_toml).collect::<Result<_, _>>()?),
        Value::Object(map) => {
            let mut table = toml_edit::InlineTable::new();
            for (k, v) in map {
                table.insert(k, to_toml(v)?);
            }
            toml_edit::Value::InlineTable(table)
        }
    })
}

/// A value as an admin would write it.
pub(crate) fn shown(value: &Value) -> String {
    to_toml(value).map_or_else(|_| value.to_string(), |v| v.to_string().trim().to_owned())
}

impl Spec {
    /// The limits in words: "a whole number from 1 to 16".
    pub(crate) fn limits(&self) -> Option<String> {
        match self.range {
            Some(Bounds::Whole(min, max)) => Some(format!("a whole number from {min} to {max}")),
            Some(Bounds::Decimal(min, max)) => Some(format!("a number from {min} to {max}")),
            None if !self.one_of.is_empty() => {
                let all: Vec<_> = self.one_of.iter().map(|o| shown(&Value::String(o.clone()))).collect();
                Some(format!("one of {}", all.join(", ")))
            }
            None => None,
        }
    }

    /// Whether a value is within the limits.
    pub(crate) fn allows(&self, value: &Value) -> Result<(), String> {
        if self.synced && value.to_string().len() > MAX_SYNCED {
            return Err(format!("must be at most {MAX_SYNCED} bytes long, since it's sent to players"));
        }
        let ok = match self.range {
            Some(Bounds::Whole(min, max)) => value.as_i64().is_some_and(|n| (min..=max).contains(&n)),
            Some(Bounds::Decimal(min, max)) => value.as_f64().is_some_and(|n| (min..=max).contains(&n)),
            None => self.one_of.is_empty() || value.as_str().is_some_and(|s| self.one_of.iter().any(|o| o == s)),
        };
        if ok { Ok(()) } else { Err(format!("must be {}", self.limits().unwrap_or_default())) }
    }

    /// The comment above it in the file.
    fn comment(&self, default: &Value, waits: bool) -> String {
        let mut out = String::from("\n");
        for line in self.help.lines() {
            let _ = writeln!(out, "# {}", line.trim_end());
        }
        let notes = self.notes(default, waits);
        if !notes.is_empty() {
            let _ = writeln!(out, "# {notes}");
        }
        out
    }

    /// Its limits, default, and whether a change waits: "1 to 16. Default: 8."
    pub(crate) fn notes(&self, default: &Value, waits: bool) -> String {
        let mut notes = Vec::new();
        match self.range {
            Some(Bounds::Whole(min, max)) => notes.push(format!("{min} to {max}.")),
            Some(Bounds::Decimal(min, max)) => notes.push(format!("{min} to {max}.")),
            None => {
                if let Some(mut limits) = self.limits() {
                    limits[..1].make_ascii_uppercase();
                    notes.push(limits + ".");
                }
            }
        }
        if !default.is_object() {
            notes.push(format!("Default: {}.", shown(default)));
        }
        if waits {
            notes.push("A change needs a restart.".to_owned());
        }
        notes.join(" ")
    }
}

fn check_name(name: &str) -> Result<(), String> {
    let part = |p: &str| !p.is_empty() && p.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_'));
    if name.len() > MAX_NAME {
        return Err(format!("setting `{name}`: a name is at most {MAX_NAME} characters"));
    }
    if !name.split('.').all(part) {
        return Err(format!("setting \"{name}\": a name is lowercase letters, digits and `_`, with dots for tables (\"sense.radius\")"));
    }
    Ok(())
}

impl ModSettings {
    /// Moved out, for a package to add to while its `register` runs.
    pub(crate) fn taken(&mut self) -> Self {
        let empty = Self { owner: self.owner, path: None, file: File::Unread, declared: Vec::new(), own: None, errors: Vec::new() };
        std::mem::replace(self, empty)
    }

    fn error(&mut self, message: impl Into<String>) {
        self.errors.push(message.into());
    }

    fn load(&mut self) {
        if !matches!(self.file, File::Unread) {
            return;
        }
        let Some(path) = &self.path else {
            self.file = File::Missing;
            return;
        };
        self.file = match read_file(path).and_then(|t| t.map(|t| parse(path, &t)).transpose()) {
            Ok(Some(doc)) => File::Read(doc),
            Ok(None) => File::Missing,
            Err(e) => {
                self.error(e);
                File::Broken
            }
        };
    }

    /// Where a mistake is, for its message: "config/weld/gems.toml, line 3".
    pub(crate) fn place(&self, line: Option<usize>) -> String {
        let path = self.path.as_ref().map(|p| shown_path(p)).unwrap_or_default();
        line.map_or_else(|| path.clone(), |l| format!("{path}, line {l}"))
    }

    /// Adds a setting: its number (per mod, in order) and the value to start with (JSON text). Mistakes go in the
    /// list and give the default, so the mod registers on and every mistake is found.
    pub(crate) fn declare(&mut self, spec: Spec) -> (u32, String) {
        self.load();
        let name = spec.name.clone();
        let default: Value = serde_json::from_str(&spec.default).unwrap_or(Value::Null);
        let mut good = !default.is_null();
        if let Err(e) = check_name(&name) {
            self.error(e);
            good = false;
        }
        for other in &self.declared {
            let other = &other.spec.name;
            let inside = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|rest| rest.starts_with('.'));
            let clash = if *other == name {
                format!("setting `{name}` is declared twice")
            } else if inside(&name, other) || inside(other, &name) {
                format!("settings `{other}` and `{name}`: a name can't also be another one's table")
            } else {
                continue;
            };
            self.errors.push(clash);
            good = false;
            break;
        }
        if matches!(spec.range, Some(Bounds::Whole(min, max)) if min > max) || matches!(spec.range, Some(Bounds::Decimal(min, max)) if !(min <= max)) {
            self.error(format!("setting `{name}`: its range ends before it starts"));
            good = false;
        } else if good && let Err(e) = spec.allows(&default) {
            self.error(format!("setting `{name}`: its default {} {e}", shown(&default)));
            good = false;
        }
        if good && let Err(e) = to_toml(&default) {
            self.error(format!("setting `{name}`: its default has {e}"));
            good = false;
        }
        let (mut from_file, mut at) = (None, None);
        if good && let File::Read(doc) = &self.file {
            match find(doc, &name) {
                Ok(Found::Nothing) => {}
                Ok(Found::Value { value, line, written }) => match spec.allows(&value) {
                    Ok(()) => (from_file, at) = (Some(value), line),
                    Err(e) => {
                        let place = self.place(line);
                        self.error(format!("{place}: `{name}` is {written}, but {e}{}", works(&name, &default)));
                    }
                },
                Err((line, e)) => {
                    let place = self.place(line);
                    self.error(format!("{place}: {e}{}", works(&name, &default)));
                }
            }
        }
        let value = from_file.as_ref().unwrap_or(&default).to_string();
        let n = u32::try_from(self.declared.len()).unwrap_or(u32::MAX);
        self.declared.push(Declared { spec, default, from_file, line: at, value: value.clone(), at_start: false, next: None, keep: None });
        (n, value)
    }

    /// The mod read the value `declare` gave: how it came out (JSON text), or why the mod refused it.
    pub(crate) fn checked(&mut self, n: u32, read: Result<String, String>) {
        let place = self.declared.get(n as usize).map(|d| self.place(d.line));
        let (Some(d), Some(place)) = (self.declared.get_mut(n as usize), place) else {
            self.error(format!("a value for setting number {n}, which it never declared"));
            return;
        };
        let why = match read {
            Ok(value) => {
                d.value = value;
                return;
            }
            Err(why) => why,
        };
        d.value = d.default.to_string();
        let name = &d.spec.name;
        let message = match &d.from_file {
            Some(value) => format!("{place}: `{name}` is {}, which is refused: {why}{}", shown(value), works(name, &d.default)),
            None => format!("setting `{name}`: {why}"),
        };
        self.error(message);
    }

    /// The setting was read while the mod registered.
    pub(crate) fn mark_at_start(&mut self, n: u32) {
        if let Some(d) = self.declared.get_mut(n as usize) {
            d.at_start = true;
        }
    }

    /// The file's keys that no setting has, each with what it may have meant.
    pub(crate) fn unknown_keys(&self) -> Vec<String> {
        let File::Read(doc) = &self.file else { return Vec::new() };
        let mut unknown = Vec::new();
        self.unknown_in(doc.as_table(), "", &mut unknown);
        unknown
            .into_iter()
            .map(|(name, span)| {
                let place = self.place(span.map(|s: std::ops::Range<usize>| line_of(doc.raw(), s.start)));
                let near = self
                    .declared
                    .iter()
                    .map(|d| (distance(&name, &d.spec.name), &d.spec.name))
                    .min()
                    .filter(|(far, meant)| *far > 0 && *far <= 2.max(meant.len() / 4));
                let hint = near.map(|(_, n)| format!("; did you mean `{n}`?")).unwrap_or_default();
                format!("{place}: `{name}` isn't a setting of {}{hint}", self.owner)
            })
            .collect()
    }

    fn unknown_in(&self, table: &dyn TableLike, prefix: &str, out: &mut Vec<(String, Option<std::ops::Range<usize>>)>) {
        for (key, item) in table.iter() {
            let name = format!("{prefix}{key}");
            let span = table.key(key).and_then(Key::span).or_else(|| item.span());
            if let Some(d) = self.declared.iter().find(|d| d.spec.name == name) {
                // a struct's own fields: those that aren't in the value as the mod read it
                if let (Some(file), Ok(read)) = (&d.from_file, serde_json::from_str::<Value>(&d.value)) {
                    let mut lost = Vec::new();
                    lost_keys(file, &read, &name, &mut lost);
                    out.extend(lost.into_iter().map(|n| (n, span.clone())));
                }
                continue;
            }
            let inside = format!("{name}.");
            match item.as_table_like() {
                Some(t) if self.declared.iter().any(|d| d.spec.name.starts_with(&inside)) => self.unknown_in(t, &inside, out),
                _ => out.push((name, span)),
            }
        }
    }

    /// Makes the file, or adds the settings it lacks. Reads it again first: the start may have waited on a question
    /// while the admin edited it. What it did, for the log.
    pub(crate) fn write_missing(&self) -> Result<Option<String>, String> {
        let Some(path) = &self.path else { return Ok(None) };
        let old = read_file(path).map_err(|e| format!("{e}; its new settings aren't added"))?;
        if let Some(text) = &old {
            parse(path, text).map_err(|e| format!("{e}; its new settings aren't added"))?;
        }
        let made = old.is_none();
        let text = old.unwrap_or_else(|| self.header());
        let (new, added) = self.with_missing(&text).map_err(|e| format!("{}: {e}; its new settings aren't added", shown_path(path)))?;
        if added.is_empty() {
            return Ok(None);
        }
        write(path, &new).map_err(|e| format!("couldn't write {}: {e} (the server runs with the right values)", shown_path(path)))?;
        Ok(Some(if made {
            format!("made {} with {}'s settings", shown_path(path), self.owner)
        } else {
            format!("added {} to {}, at the default", added.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", "), shown_path(path))
        }))
    }

    fn header(&self) -> String {
        format!("# Settings of {}. Weld adds new ones as the mod gets them; your changes stay.\n", self.owner)
    }

    /// A copy for work on its file off the main loop.
    pub(crate) fn snapshot(&self) -> Self {
        Self { owner: self.owner, path: self.path.clone(), file: File::Unread, declared: self.declared.clone(), own: self.own, errors: Vec::new() }
    }

    /// Changes setting `n` in the file, read fresh, and only that: the admin's other lines stay. A file that's gone is
    /// made again, with the settings as the server has them.
    pub(crate) fn write_value(&self, n: usize, new: &Value) -> Result<(), String> {
        let path = self.path.as_ref().ok_or("there are no settings files here")?;
        let old = read_file(path)?;
        if let Some(text) = &old {
            parse(path, text)?;
        }
        let text = self.with_value(old.as_deref(), n, new).map_err(|e| format!("{}: {e}", shown_path(path)))?;
        if old.is_some_and(|old| old == text) {
            return Ok(());
        }
        write(path, &text).map_err(|e| format!("couldn't write {}: {e}", shown_path(path)))
    }

    fn with_value(&self, text: Option<&str>, n: usize, new: &Value) -> Result<String, String> {
        let d = self.declared.get(n).ok_or("no such setting")?;
        let base = match text {
            Some(text) => text.to_owned(),
            None => {
                let (mut text, _) = self.with_missing(&self.header())?;
                for (i, other) in self.declared.iter().enumerate().filter(|(i, _)| *i != n) {
                    if let Some(value) = &other.from_file {
                        text = self.with_value(Some(&text), i, value)?;
                    }
                }
                text
            }
        };
        let (text, _) = edited(&base, |doc| {
            put(doc, d, new)?;
            Ok(vec![d.spec.name.clone()])
        })?;
        let written = Document::parse(text.trim_start_matches(BOM).to_owned()).map_err(|e| e.message().to_owned())?;
        match find(&written, &d.spec.name) {
            Ok(Found::Value { value, .. }) if value == *new => Ok(text),
            _ => Err("the new value wouldn't read back the same".to_owned()),
        }
    }

    /// The file's text with every setting it lacks at its default, and their names.
    fn with_missing(&self, text: &str) -> Result<(String, Vec<String>), String> {
        edited(text, |doc| {
            let mut added = Vec::new();
            for d in &self.declared {
                if insert_missing(doc, d)? {
                    added.push(d.spec.name.clone());
                }
            }
            Ok(added)
        })
    }
}

/// Edits a file's text: `edit` answers which settings it changed; every other value must stay exactly what it was.
fn edited(text: &str, edit: impl FnOnce(&mut DocumentMut) -> Result<Vec<String>, String>) -> Result<(String, Vec<String>), String> {
    let bom = text.starts_with(BOM);
    let windows = text.contains("\r\n");
    let text = text.trim_start_matches(BOM);
    let mut doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.message().to_owned())?;
    // A file of comments only: to toml_edit they're what follows the last setting, so they'd end up below.
    let mut top = String::new();
    if doc.as_table().is_empty() {
        doc = DocumentMut::new();
        text.clone_into(&mut top);
        if !top.is_empty() && !top.ends_with('\n') {
            top.push('\n');
        }
    }
    let changed = edit(&mut doc)?;
    let mut new = top + &doc.to_string();
    // The admin's values must be exactly what they were: checked, since a table can be written in many ways.
    let before = Document::parse(text.to_owned()).map_err(|e| e.message().to_owned())?;
    let after = Document::parse(new.clone()).map_err(|e| format!("the change would break it ({})", e.message()))?;
    let (mut old, mut now) = (to_json(before.as_item())?, to_json(after.as_item())?);
    for name in &changed {
        remove(&mut old, name);
        remove(&mut now, name);
    }
    if !same_without_empty_tables(&old, &now) {
        return Err("the change would touch other settings".to_owned());
    }
    if windows {
        new = new.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    if bom {
        new.insert(0, BOM);
    }
    Ok((new, changed))
}

/// Gives a setting a new value in the document.
fn put(doc: &mut DocumentMut, d: &Declared, new: &Value) -> Result<(), String> {
    insert_missing(doc, d)?;
    let mut table: &mut dyn TableLike = doc.as_table_mut();
    let mut parts = d.spec.name.split('.').peekable();
    while let Some(part) = parts.next() {
        let item = table.get_mut(part).ok_or("a table is missing")?;
        if parts.peek().is_none() {
            return replace(item, new);
        }
        table = item.as_table_like_mut().ok_or_else(|| format!("`{part}` isn't a table"))?;
    }
    Ok(())
}

/// Replaces a value, keeping the comments around it; a table is changed key by key.
fn replace(item: &mut Item, new: &Value) -> Result<(), String> {
    if to_json(item).is_ok_and(|old| old == *new) {
        return Ok(());
    }
    if let (Some(table), Value::Object(map)) = (item.as_table_like_mut(), new) {
        let gone: Vec<String> = table.iter().map(|(k, _)| k.to_owned()).filter(|k| !map.contains_key(k)).collect();
        for key in &gone {
            table.remove(key);
        }
        for (key, value) in map {
            match table.get_mut(key) {
                Some(old) => replace(old, value)?,
                None => {
                    table.insert(key, Item::Value(to_toml(value)?));
                }
            }
        }
        // the last key of a `{ .. }` takes the space before the `}` with it
        if !gone.is_empty() && let Item::Value(toml_edit::Value::InlineTable(t)) = item {
            t.fmt();
        }
        return Ok(());
    }
    let mut value = to_toml(new)?;
    if let Item::Value(old) = item {
        *value.decor_mut() = old.decor().clone();
    }
    *item = Item::Value(value);
    Ok(())
}

/// Puts a setting in the document at its default, under its comment, unless it's there.
fn insert_missing(doc: &mut DocumentMut, d: &Declared) -> Result<bool, String> {
    let parts: Vec<&str> = d.spec.name.split('.').collect();
    let Some((last, parents)) = parts.split_last() else { return Ok(false) };
    let mut table: &mut dyn TableLike = doc.as_table_mut();
    // a comment needs a line of its own, which an inline or dotted table doesn't give
    let mut own_line = true;
    for part in parents {
        if !table.contains_key(part) {
            let item = if own_line {
                let mut new = Table::new();
                new.decor_mut().set_prefix("\n");
                Item::Table(new)
            } else {
                Item::Value(toml_edit::Value::InlineTable(toml_edit::InlineTable::new()))
            };
            table.insert(part, item);
        }
        let item = table.get_mut(part).ok_or("a table is missing")?;
        own_line &= matches!(item, Item::Table(t) if !t.is_dotted());
        table = item.as_table_like_mut().ok_or_else(|| format!("`{part}` isn't a table"))?;
    }
    if table.contains_key(last) {
        return Ok(false);
    }
    let comment = if own_line { d.spec.comment(&d.default, d.waits()) } else { String::new() };
    // a struct or map gets a `[table]` of its own, a line for each field
    if own_line && let Value::Object(map) = &d.default && !map.is_empty() {
        let mut new = Table::new();
        for (k, v) in map {
            new.insert(k, Item::Value(to_toml(v)?));
        }
        new.decor_mut().set_prefix(comment);
        table.insert(last, Item::Table(new));
        return Ok(true);
    }
    table.insert(last, Item::Value(to_toml(&d.default)?));
    if own_line && let Some(mut key) = table.key_mut(last) {
        key.leaf_decor_mut().set_prefix(comment);
    }
    Ok(true)
}

fn remove(value: &mut Value, name: &str) {
    let (parents, last) = name.rsplit_once('.').map_or((None, name), |(p, l)| (Some(p), l));
    let parent = parents.into_iter().flat_map(|p| p.split('.')).try_fold(value, |v, key| v.get_mut(key));
    if let Some(Value::Object(map)) = parent {
        map.remove(last);
    }
}

/// Equal, but a `[table]` made for a new setting may be there, empty now.
fn same_without_empty_tables(a: &Value, b: &Value) -> bool {
    let empty = |v: &Value| v.as_object().is_some_and(|m| m.values().all(|v| v.as_object().is_some_and(serde_json::Map::is_empty)));
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            a.iter().all(|(k, v)| b.get(k).is_some_and(|w| same_without_empty_tables(v, w))) && b.iter().all(|(k, v)| a.contains_key(k) || empty(v))
        }
        _ => a == b,
    }
}

/// Written beside it and renamed, so a crash leaves the old file or the new one.
fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let beside = path.with_extension("toml.new");
    std::fs::write(&beside, text)?;
    std::fs::rename(&beside, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&beside);
    })
}

/// "; a line that works: `radius = 8`", for a mistake's message.
pub(crate) fn works(name: &str, default: &Value) -> String {
    let key = name.rsplit('.').next().unwrap_or(name);
    if default.is_object() { String::new() } else { format!(" (a line that works: `{key} = {}`)", shown(default)) }
}

/// The keys of `file` that `read` doesn't have.
fn lost_keys(file: &Value, read: &Value, at: &str, out: &mut Vec<String>) {
    match (file, read) {
        (Value::Object(file), Value::Object(read)) => {
            for (key, value) in file {
                let name = format!("{at}.{key}");
                match read.get(key) {
                    Some(r) => lost_keys(value, r, &name, out),
                    None => out.push(name),
                }
            }
        }
        (Value::Array(file), Value::Array(read)) if file.len() == read.len() => {
            for (f, r) in file.iter().zip(read) {
                lost_keys(f, r, at, out);
            }
        }
        _ => {}
    }
}

/// How many letters to add, drop or change to turn one name into the other.
pub(crate) fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut before = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let next = (before + usize::from(x != *y)).min(row[j] + 1).min(row[j + 1] + 1);
            before = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}

// ---- What a woven mod calls ----

/// A setting being declared; see `Registrar::setting`.
#[must_use = "finish the setting with .register()"]
pub struct SettingBuilder<'r, 'a, T: 'static> {
    reg: &'r mut Registrar<'a>,
    spec: Spec,
    /// The default as JSON, or why it can't be.
    default: Result<Value, String>,
    setting: Setting<T>,
    check: Option<Check<T>>,
}

impl<T: SettingValue> SettingBuilder<'_, '_, T> {
    /// The comment above it in the file.
    pub fn help(mut self, text: &str) -> Self {
        text.clone_into(&mut self.spec.help);
        self
    }

    /// The smallest and largest value allowed.
    pub fn range(mut self, min: T, max: T) -> Self
    where
        T: Number,
    {
        self.spec.range = Some(T::bounds(min, max));
        self
    }

    /// The names of an enum's values, for Weld's own settings: shown, and completed in the command.
    pub(crate) fn names(mut self, names: &[&str]) -> Self {
        self.spec.one_of = names.iter().map(|&n| n.to_owned()).collect();
        self
    }

    /// Any other rule for the value: `Err` says why not. It can't look at other settings (values that belong together
    /// go in one struct).
    pub fn check(mut self, rule: impl Fn(&T) -> Result<(), String> + Send + Sync + 'static) -> Self {
        self.check = Some(Box::new(rule));
        self
    }

    /// Sends it to the mod's client part. Players can read it there: not for secrets.
    pub fn synced(mut self) -> Self {
        self.spec.synced = true;
        self
    }

    /// A change waits for the next start: for a setting read once after registering (`on_server_started`). One read in
    /// `register` waits by itself.
    pub const fn needs_restart(mut self) -> Self {
        self.spec.needs_restart = true;
        self
    }

    /// Runs after a change while the server runs, with the new value.
    pub fn on_change(mut self, hook: impl Fn(&ServerEvent<'_>, T) + Send + Sync + 'static) -> Self {
        let setting = self.setting;
        self.spec.on_change = Some(Hook::Native(Arc::new(move |ev: &ServerEvent<'_>| hook(ev, setting.get()))));
        self
    }

    /// Reads it from the mod's file. The handle works from now on.
    pub fn register(self) -> Setting<T> {
        let Self { reg, mut spec, default, setting, check } = self;
        let owner = reg.owner;
        if reg.settings.late {
            reg.error(format!("setting `{}` is declared inside `blocks().each`; declare it in `register`", spec.name));
            return setting;
        }
        if super::super::OWN_CONFIG.contains(&owner) {
            reg.error(format!("setting `{}`: the mod has a `config.toml` of its own; use one or the other", spec.name));
            return setting;
        }
        let of = reg.settings.of(owner);
        spec.default = default.as_ref().unwrap_or(&Value::Null).to_string();
        let (n, value) = of.declare(spec);
        match default {
            Ok(default) => {
                let kept = Kept { setting, default, check };
                of.checked(n, kept.set(&value));
                of.declared[n as usize].keep = Some(Arc::new(kept));
            }
            Err(why) => of.checked(n, Err(why)),
        }
        setting
    }
}

impl SettingBuilder<'_, '_, String> {
    /// The texts allowed.
    pub fn one_of<S: Into<String>>(mut self, values: impl IntoIterator<Item = S>) -> Self {
        self.spec.one_of = values.into_iter().map(Into::into).collect();
        self
    }
}

impl<'a> Registrar<'a> {
    /// A setting admins can change, in `config/weld/<mod id>.toml` (made on the first start):
    /// `let radius = reg.setting("sense_radius", 8).range(1, 16).help("How far it reaches.").register();`, then
    /// `radius.get()` in any hook. Its type is the default's: a number, `bool`, `String`, a list, a map, or a struct
    /// with serde's derives. `name`: lowercase letters, digits and `_`, with dots for tables.
    pub fn setting<T: SettingValue>(&mut self, name: &str, default: T) -> SettingBuilder<'_, 'a, T> {
        let encoded = setting::encode(&default);
        SettingBuilder {
            reg: self,
            spec: Spec { name: name.to_owned(), ..Spec::default() },
            default: encoded,
            setting: Setting::new(default),
            check: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Serialize};
    use steel_registry::Registry;

    use super::*;

    /// A folder of its own, with `t.toml` holding `text`.
    fn folder(name: &str, text: Option<&str>) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("weld-settings-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        if let Some(text) = text {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("t.toml"), text).unwrap();
        }
        dir
    }

    /// Registers as mod `t` with that folder's file, and looks at what came out.
    fn with<R>(dir: &Path, register: impl FnOnce(&mut Registrar<'_>) -> R) -> (R, Settings, Vec<String>) {
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        reg.settings = Settings::in_dir(Some(dir.to_owned()));
        reg.owner = "t";
        let out = register(&mut reg);
        let mut settings = std::mem::take(&mut reg.settings);
        let mut errors = std::mem::take(&mut reg.errors);
        errors.extend(settings.mistakes());
        (out, settings, errors)
    }

    fn text(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("t.toml")).unwrap()
    }

    fn standard(reg: &mut Registrar<'_>) -> (Setting<i32>, Setting<f32>, Setting<String>, Setting<bool>) {
        (
            reg.setting("sense.radius", 8).range(1, 16).help("How far.\nIn blocks.").register(),
            reg.setting("speed", 0.4_f32).range(0.1, 2.0).register(),
            reg.setting("mode", "ask".to_owned()).one_of(["ask", "stop"]).register(),
            reg.setting("on", true).needs_restart().register(),
        )
    }

    /// A missing file is made with the defaults, but only by `write_missing` (bug E4), and reads back the same.
    #[test]
    fn the_file_is_made_with_help_limits_and_defaults() {
        let dir = folder("made", None);
        let (_, settings, errors) = with(&dir, standard);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(!dir.exists(), "registering writes nothing");
        settings.mods()[0].write_missing().unwrap();
        assert_eq!(
            text(&dir),
            "# Settings of t. Weld adds new ones as the mod gets them; your changes stay.\n\n\
             # 0.1 to 2. Default: 0.4.\nspeed = 0.4\n\n\
             # One of \"ask\", \"stop\". Default: \"ask\".\nmode = \"ask\"\n\n\
             # Default: true. A change needs a restart.\non = true\n\n\
             [sense]\n\n# How far.\n# In blocks.\n# 1 to 16. Default: 8.\nradius = 8\n"
        );
        let ((radius, speed, mode, on), settings, errors) = with(&dir, standard);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!((radius.get(), speed.get(), mode.get().as_str(), on.get()), (8, 0.4, "ask", true));
        assert_eq!(settings.mods()[0].write_missing(), Ok(None), "nothing to add");
        assert_eq!(settings.mods()[0].unknown_keys(), Vec::<String>::new());
    }

    /// Bugs E2 and E3: only the new settings' lines differ, also with Windows line ends, a byte order mark, unknown
    /// keys and a file that ends in a table.
    #[test]
    fn adding_settings_keeps_the_admins_file() {
        let old = "\u{feff}# mine\r\nmode = 'stop'   # stay\r\nold_key = [1,\r\n  2]\r\n\r\n[other]\r\nx = 1\r\n# the end\r\n";
        let dir = folder("kept", Some(old));
        let ((radius, _, mode, _), settings, errors) = with(&dir, standard);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!((radius.get(), mode.get().as_str()), (8, "stop"));
        settings.mods()[0].write_missing().unwrap();
        let new = text(&dir);
        let mut lines = new.split("\r\n");
        for line in old.split("\r\n").filter(|l| !l.is_empty()) {
            assert!(lines.any(|l| l == line), "{line:?} is there, in order, in\n{new}");
        }
        assert!(!new.replace("\r\n", "").contains('\n'), "Windows line ends throughout");
        let ((radius, speed, ..), settings, errors) = with(&dir, standard);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!((radius.get(), speed.get()), (8, 0.4), "speed isn't inside [other]");
        assert_eq!(settings.mods()[0].write_missing(), Ok(None));
        assert_eq!(settings.mods()[0].unknown_keys().len(), 2, "old_key and other");
    }

    /// Bug E2: a `set` changes its own value only, however the file has it, and keeps the comments around it.
    #[test]
    fn a_new_value_keeps_everything_else() {
        let declare = |reg: &mut Registrar<'_>| {
            reg.setting("sense.radius", 8).register();
            reg.setting("limits", limits()).register();
        };
        let new = serde_json::json!({ "most": 6, "name": "y", "per_world": { "b": 1 } });
        for (i, (old, n, new, want)) in [
            ("a = 0x10 # hex\n[sense] # s\nradius = 3 # near\n[z]\n", 0, 5.into(), "a = 0x10 # hex\n[sense] # s\nradius = 5 # near\n[z]\n"),
            ("sense.radius = 3\n", 0, 5.into(), "sense.radius = 5\n"),
            ("sense = { radius = 3, x = 1 } # s\n", 0, 5.into(), "sense = { radius = 5, x = 1 } # s\n"),
            ("[limits]\n# many\nmost = 5 # five\nextra = 1\nname = \"x\"\n[limits.per_world]\n# bee\nb = 2\n", 1, new.clone(),
                "[limits]\n# many\nmost = 6 # five\nname = \"y\"\n[limits.per_world]\n# bee\nb = 1\n"),
        ].into_iter().enumerate() {
            let dir = folder(&format!("value{i}"), Some(old));
            let (_, settings, errors) = with(&dir, declare);
            assert!(errors.is_empty() || i == 3, "{errors:?}");
            settings.mods()[0].snapshot().write_value(n, &new).unwrap();
            assert_eq!(text(&dir), want);
        }
        let dir = folder("value", Some("x = 1\n"));
        with(&dir, declare).1.mods()[0].write_value(0, &3.into()).unwrap();
        assert!(text(&dir).starts_with("x = 1\n") && text(&dir).contains("# Default: 8.\nradius = 3\n"), "{}", text(&dir));
    }

    /// The ways a table can be written: each still gets its new setting, and stays valid.
    #[test]
    fn settings_are_added_to_any_kind_of_table() {
        for (i, old) in ["sense = { far = 1 }\n", "sense.far = 1\n", "[sense]\nfar = 1\n", "[sense.deep]\nx = 1\n", "[a]\n[sense]\n[b]\n"].iter().enumerate() {
            let dir = folder(&format!("table{i}"), Some(old));
            let (_, settings, errors) = with(&dir, standard);
            assert!(errors.is_empty(), "{old:?}: {errors:?}");
            let did = settings.mods()[0].write_missing().unwrap_or_else(|e| panic!("{old:?}: {e}"));
            assert!(did.is_some_and(|d| d.contains("`sense.radius`")), "{old:?}");
            let (_, settings, errors) = with(&dir, standard);
            assert!(errors.is_empty() && settings.mods()[0].write_missing() == Ok(None), "{old:?}:\n{}", text(&dir));
        }
    }

    /// Bug E1: every mistake is listed with its line, and each setting that has one keeps its default meanwhile.
    #[test]
    fn every_bad_value_is_an_error_with_its_line() {
        let dir = folder("bad", Some("speed = inf\nmode = \"no\"\non = 3\n\n[sense]\nradius = \"big\"\n"));
        let ((radius, speed, mode, on), _, errors) = with(&dir, standard);
        assert_eq!((radius.get(), speed.get(), mode.get().as_str(), on.get()), (8, 0.4, "ask", true));
        assert_eq!(errors.len(), 4, "{errors:#?}");
        for (error, want) in errors.iter().zip([
            &["t.toml, line 6: `sense.radius` is \"big\", but must be a whole number from 1 to 16", "`radius = 8`"][..],
            &["line 1: `speed` can't be `inf`"],
            &["line 2: `mode` is \"no\", but must be one of \"ask\", \"stop\""],
            &["line 3: `on` is 3, which is refused: invalid type: integer `3`, expected a boolean", "`on = true`"],
        ]) {
            for w in want {
                assert!(error.contains(w), "{error}\nshould contain {w}");
            }
        }
        for (text, want) in [("a = [\n", "isn't valid TOML"), ("a = 1\na = 2\n", "line 2 isn't valid TOML"), ("sense = 3\n", "`sense` must be a table")] {
            let (_, _, errors) = with(&folder("broken", Some(text)), standard);
            assert!(errors.len() == 1 && errors[0].contains(want), "{text:?}: {errors:?}");
        }
        let dir = folder("huge", Some(&"#".repeat(1 << 21)));
        assert!(with(&dir, standard).2[0].contains("larger than 1 MiB"));
    }

    #[test]
    fn a_misspelled_setting_gets_a_hint() {
        let dir = folder("unknown", Some("speeed = 1\nzebra = 2\n[sense]\nradus = 3\n"));
        let (_, settings, errors) = with(&dir, standard);
        assert!(errors.is_empty(), "{errors:?}");
        let unknown = settings.mods()[0].unknown_keys();
        assert_eq!(unknown.len(), 3, "{unknown:?}");
        assert!(unknown[0].contains("line 1: `speeed` isn't a setting of t; did you mean `speed`?"), "{unknown:?}");
        assert!(unknown[1].ends_with("`zebra` isn't a setting of t"), "{unknown:?}");
        assert!(unknown[2].contains("line 4: `sense.radus`") && unknown[2].contains("`sense.radius`?"), "{unknown:?}");
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Limits {
        most: u32,
        name: String,
        #[serde(default)]
        extra: u8,
        note: Option<String>,
        per_world: BTreeMap<String, i32>,
    }

    fn limits() -> Limits {
        Limits { most: 5, name: "x".into(), extra: 7, note: None, per_world: [("minecraft:the_nether".into(), 4), ("b".into(), 2)].into() }
    }

    /// Bug E18: a struct lacking fields a newer version added gets those serde needs from the default, and no others.
    #[test]
    fn a_struct_setting_survives_new_fields() {
        let dir = folder("struct", None);
        let declare = |reg: &mut Registrar<'_>| reg.setting("limits", limits()).register();
        let (_, settings, errors) = with(&dir, declare);
        assert!(errors.is_empty(), "{errors:?}");
        settings.mods()[0].write_missing().unwrap();
        let made = text(&dir);
        assert!(made.contains("[limits]\n") && made.contains("\"minecraft:the_nether\" = 4") && !made.contains("note"), "{made}");
        assert_eq!(with(&dir, declare).0.get(), limits(), "reads back");

        let dir = folder("struct", Some("[limits]\nmost = 9\nnaem = 1\nper_world = { b = 3 }\n"));
        let (setting, settings, errors) = with(&dir, declare);
        assert!(errors.is_empty(), "{errors:?}");
        let want = Limits { most: 9, name: "x".into(), extra: 0, note: None, per_world: [("b".into(), 3)].into() };
        assert_eq!(setting.get(), want, "only `name` is filled in: a key taken out of a map stays out");
        assert_eq!(settings.mods()[0].write_missing(), Ok(None), "the file is left as it is");
        let unknown = settings.mods()[0].unknown_keys();
        assert!(unknown.len() == 1 && unknown[0].contains("`limits.naem`"), "{unknown:?}");
        let (_, _, errors) = with(&folder("struct", Some("limits = { most = -1 }\n")), declare);
        assert!(errors.len() == 1 && errors[0].contains("invalid value"), "the first error is the one shown: {errors:?}");
    }

    /// Bug E6: a setting read while registering is a start setting; one read by a `.check` or later isn't.
    #[test]
    fn a_setting_read_while_registering_waits_for_a_restart() {
        let dir = folder("start", None);
        let ((a, b, c), mut settings, errors) = with(&dir, |reg| {
            let a = reg.setting("a", 1).register();
            let b = reg.setting("b", 1).check(move |_| { let _ = a.get(); Ok(()) }).register();
            let c = reg.setting("c", 1).register();
            assert_eq!(c.get(), 1);
            (a, b, c)
        });
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!((a.get(), b.get(), c.get()), (1, 1, 1), "read after registering");
        let marked: Vec<_> = settings.of("t").declared.iter().map(|d| d.keep.as_ref().unwrap().read_at_start()).collect();
        assert_eq!(marked, [false, false, true]);
    }

    #[test]
    fn a_mods_own_mistakes_are_registration_errors() {
        let dir = folder("own", Some("fine = 5\n"));
        let (fine, _, errors) = with(&dir, |reg| {
            reg.setting("Bad", 1).register();
            reg.setting("a..b", 1).register();
            reg.setting("twice", 1).register();
            reg.setting("twice", 1).register();
            reg.setting("twice.inside", 1).register();
            reg.setting("out", 5).range(6, 9).register();
            reg.setting("backwards", 5).range(9, 1).register();
            reg.setting("nan", f64::NAN).register();
            reg.setting("none", None::<u8>).register();
            reg.setting("list", vec![None::<u8>]).register();
            reg.setting("huge", u64::MAX).register();
            reg.setting("refused", 1).check(|_| Err("not today".into())).register();
            reg.setting("fine", 1).check(|n| if *n == 5 { Err("no fives".into()) } else { Ok(()) }).register()
        });
        assert_eq!(fine.get(), 1);
        for want in ["\"Bad\"", "\"a..b\"", "`twice` is declared twice", "another one's table", "`out`: its default 5 must be", "ends before",
            "`nan`: its default is", "`none`: its default is", "`list`: its default is", "`huge`: its default has 1844", "`refused`: not today",
            "line 1: `fine` is 5, which is refused: no fives"]
        {
            assert_eq!(errors.iter().filter(|e| e.contains(want)).count(), 1, "{want} in {errors:#?}");
        }
        assert_eq!(errors.len(), 12, "{errors:#?}");
    }

    /// A setting can't be declared in the late pass, and reads there count as start reads.
    #[test]
    fn the_late_pass_reads_settings_but_declares_none() {
        let dir = folder("late", None);
        let (_, mut settings, errors) = with(&dir, |reg| {
            let s = reg.setting("s", 1).register();
            reg.blocks().with_tag("minecraft:beds").each(move |_, _| { let _ = s.get(); });
            crate::mods::weld_api::changes::run_late(reg);
        });
        assert!(errors.is_empty(), "{errors:?}");
        assert!(settings.of("t").declared[0].keep.as_ref().unwrap().read_at_start());
        let (_, _, errors) = with(&dir, |reg| {
            reg.blocks().with_tag("minecraft:beds").each(|reg, _| { reg.setting("x", 1).register(); });
            crate::mods::weld_api::changes::run_late(reg);
        });
        assert!(errors.iter().any(|e| e.contains("inside `blocks().each`")), "{errors:?}");
    }
}
