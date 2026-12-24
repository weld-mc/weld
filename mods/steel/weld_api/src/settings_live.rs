//! Changing mods' settings while the server runs (design: docs/design/step9e.md, 9e-2): `/weld config .. set` and
//! `/reload` are jobs in one queue, one at a time. A job's file work is on the blocking pool; its new values go in at
//! the end of a tick, when every world is idle, so a value never changes in the middle of one.
//!
//! Only the main loop starts jobs and applies them. No lock is held while a mod runs, or from one part of a job to the
//! next.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::sync::oneshot::{self, error::TryRecvError};
use toml_edit::Document;

use crate::command::execution::{CommandSource, SteelCommandContext};
use crate::player::Player;
use crate::server::Server;

use super::companion::Own;
use super::events_ii::{ServerEvent, ServerHandler};
use super::hooks::{CommandRun, Hook, Limits, ModRef};
use super::lock;
use super::setting::Keep;
use super::settings_file::{Declared, File, Found, ModSettings, find, parse, read_file, shown, shown_path, works};

/// The running server's settings and the changes to them (a test has its own).
#[derive(Debug)]
pub(crate) struct Live {
    /// Every mod's settings, once registration ended.
    pub(crate) mods: Mutex<Vec<ModSettings>>,
    jobs: Mutex<Jobs>,
}

pub(crate) static LIVE: Live = Live::new(Vec::new());

#[derive(Debug)]
struct Jobs {
    waiting: VecDeque<Job>,
    active: Option<Active>,
}

struct Job {
    work: Work,
    /// Told how it went; nobody may be listening any more.
    report: oneshot::Sender<Report>,
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Job").field(&self.work).finish()
    }
}

#[derive(Debug, Clone)]
enum Work {
    Set { owner: &'static str, n: usize, new: Value },
    Reload,
}

#[derive(Debug)]
struct Active {
    job: Job,
    files: oneshot::Receiver<Files>,
}

/// What a job's file work came to.
#[derive(Debug)]
enum Files {
    Written(Result<(), String>),
    Read(Vec<(&'static str, Result<Document<String>, String>)>),
}

/// What a job did, in lines for whoever asked: what's done, and what's wrong.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) done: Vec<String>,
    pub(crate) wrong: Vec<String>,
}

impl Report {
    fn wrong(line: impl Into<String>) -> Self {
        Self { done: Vec::new(), wrong: vec![line.into()] }
    }
}

/// A new value for a setting, on its way in.
struct New {
    n: usize,
    /// The file's value; `None`: the file hasn't got it (so it's the default).
    from_file: Option<Value>,
    line: Option<usize>,
}

/// What a mod said to new values.
enum Answer {
    Read(Vec<Result<String, String>>),
    /// It's switched off, or failed just now (which has been handled).
    Off,
    Busy,
}

/// The settings commands and hooks work on: a test's own, and none in SteelMC's own tests.
#[cfg(not(test))]
pub(crate) fn live() -> Option<&'static Live> {
    Some(&LIVE)
}
#[cfg(test)]
pub(crate) fn live() -> Option<&'static Live> {
    tests::LIVE_HERE.get()
}

/// Hook (`head` on `/reload`'s `start_reload`): reads every mod's settings file again and tells whoever asked, in a
/// message of its own; `/reload` itself goes on and doesn't wait for it.
pub(crate) fn settings_reload<R>(context: &mut &SteelCommandContext<CommandSource>) -> Option<R> {
    let live = live()?;
    if lock(&live.mods).is_empty() {
        return None;
    }
    let report = live.start(Work::Reload);
    let source = context.source().clone();
    tokio::spawn(async move {
        if let Ok(report) = report.await {
            super::settings_command::tell(&source, &report);
        }
    });
    None
}

/// The end of a server tick (from the `server_tick` hook, before the mods' handlers): worlds idle.
pub(crate) fn tick(server: &Arc<Server>) {
    if let Some(live) = live() {
        live.tick(server);
    }
}

/// A player joined (from `player_joined_event`, before the mods' own handlers): every mod's synced settings, to its
/// client part.
pub(crate) fn joined(player: &Player) {
    let Some(live) = live() else { return };
    let all: Vec<_> = lock(&live.mods).iter().map(|m| (m.owner, synced(m, |_| true))).collect();
    for (owner, values) in all {
        super::messages::send_settings(player, owner, &values);
    }
}

/// The values in use of a mod's synced settings, those `which` wants by number.
fn synced(m: &ModSettings, which: impl Fn(usize) -> bool) -> Vec<(String, String)> {
    m.declared.iter().enumerate().filter(|(n, d)| d.spec.synced && which(*n)).map(|(_, d)| (d.spec.name.clone(), d.value.clone())).collect()
}

impl Live {
    pub(crate) const fn new(mods: Vec<ModSettings>) -> Self {
        Self { mods: Mutex::new(mods), jobs: Mutex::new(Jobs { waiting: VecDeque::new(), active: None }) }
    }

    /// Changes one setting, in the file and then in use. Refused at once if the setting's limits or the mod's own check
    /// don't allow it.
    pub(crate) fn set(&self, owner: &'static str, name: &str, new: Option<Value>) -> Result<oneshot::Receiver<Report>, String> {
        let (n, new, keeps) = {
            let mods = lock(&self.mods);
            let m = mods.iter().find(|m| m.owner == owner).ok_or("that mod has no settings")?;
            let n = m.declared.iter().position(|d| d.spec.name == name).ok_or_else(|| format!("{owner} has no setting `{name}`"))?;
            let d = &m.declared[n];
            let new = new.unwrap_or_else(|| d.default.clone());
            d.spec.allows(&new).map_err(|e| format!("`{name}` can't be {}: it {e}", shown(&new)))?;
            (n, new, keeps(m))
        };
        match ask(owner, &keeps, &[(n, &new, false)]) {
            Answer::Read(read) => {
                if let Some(Err(why)) = read.into_iter().next() {
                    return Err(format!("`{name}` can't be {}: {why}", shown(&new)));
                }
            }
            Answer::Off => {} // the file can still be changed; the report says it isn't in use
            Answer::Busy => return Err("settings can't be changed from inside a mod's code".to_owned()),
        }
        Ok(self.start(Work::Set { owner, n, new }))
    }

    fn start(&self, work: Work) -> oneshot::Receiver<Report> {
        let (report, told) = oneshot::channel();
        lock(&self.jobs).waiting.push_back(Job { work, report });
        self.begin_next();
        told
    }

    /// Starts the next job's file work, unless one is active.
    fn begin_next(&self) {
        let mut jobs = lock(&self.jobs);
        if jobs.active.is_some() {
            return;
        }
        let Some(job) = jobs.waiting.pop_front() else { return };
        let (done, files) = oneshot::channel();
        let work = self.file_work(&job.work);
        tokio::task::spawn_blocking(move || {
            let _ = done.send(work());
        });
        jobs.active = Some(Active { job, files });
    }

    /// The part of a job that reads or writes files, with copies of what it needs.
    fn file_work(&self, work: &Work) -> Box<dyn FnOnce() -> Files + Send> {
        let mods = lock(&self.mods);
        match work {
            Work::Set { owner, n, new } => {
                let of = mods.iter().find(|m| m.owner == *owner).map(ModSettings::snapshot);
                let (n, new) = (*n, new.clone());
                Box::new(move || Files::Written(of.ok_or_else(|| "that mod has no settings".to_owned()).and_then(|m| m.write_value(n, &new))))
            }
            Work::Reload => {
                let paths: Vec<(&'static str, PathBuf)> = mods.iter().filter_map(|m| Some((m.owner, m.path.clone()?))).collect();
                Box::new(move || {
                    let read = |path: &PathBuf| {
                        let text = read_file(path)?.ok_or_else(|| {
                            format!("{} is gone; `/weld config <mod> <setting> reset` makes it again", shown_path(path))
                        })?;
                        parse(path, &text)
                    };
                    Files::Read(paths.iter().map(|(owner, path)| (*owner, read(path))).collect())
                })
            }
        }
    }

    fn tick(&self, server: &Arc<Server>) {
        let (job, files) = {
            let mut jobs = lock(&self.jobs);
            let Some(active) = &mut jobs.active else { return };
            let files = match active.files.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Closed) => None,
                Ok(files) => Some(files),
            };
            let Some(active) = jobs.active.take() else { return };
            (active.job, files)
        };
        let report = match (job.work, files) {
            (Work::Set { owner, n, new }, Some(Files::Written(written))) => match written {
                Ok(()) => self.written(server, owner, n, new),
                Err(e) => Report::wrong(format!("Nothing changed: {e}")),
            },
            (Work::Reload, Some(Files::Read(read))) => self.reloaded(server, read),
            _ => Report::wrong("Nothing changed: reading or writing the settings files failed (see the server log)"),
        };
        let _ = job.report.send(report);
        self.begin_next();
    }

    /// A `set`'s file is written: the value goes in.
    fn written(&self, server: &Arc<Server>, owner: &'static str, n: usize, new: Value) -> Report {
        let name = lock(&self.mods).iter().find(|m| m.owner == owner).map(|m| m.declared[n].spec.name.clone()).unwrap_or_default();
        match self.take(server, owner, vec![New { n, from_file: Some(new), line: None }], None) {
            Ok(changed) if changed.is_empty() => Report { done: vec![format!("{owner}: `{name}` is that already")], wrong: Vec::new() },
            Ok(done) => Report { done, wrong: Vec::new() },
            Err(Refused::Off) => Report::wrong(format!("Saved, but not in use: {owner} is switched off after a failure (see the server log)")),
            Err(Refused::Mistakes(why)) => Report { done: Vec::new(), wrong: why.into_iter().map(|w| format!("Saved, but not in use: {w}")).collect() },
        }
    }

    /// A reload's files are read: each mod's changes go in, or none of that mod's.
    fn reloaded(&self, server: &Arc<Server>, files: Vec<(&'static str, Result<Document<String>, String>)>) -> Report {
        let mut report = Report::default();
        let mut refused = false;
        for (owner, doc) in files {
            let done = doc.map_err(|e| Refused::Mistakes(vec![e])).and_then(|doc| self.reload_mod(server, owner, doc));
            match done {
                Ok(lines) => report.done.extend(lines),
                Err(Refused::Off) => {
                    refused = true;
                    report.wrong.push(format!("{owner} is switched off after a failure, so its settings stay as they were"));
                }
                Err(Refused::Mistakes(why)) => {
                    refused = true;
                    report.wrong.extend(why);
                    report.wrong.push(format!("{owner}'s settings stay as they were"));
                }
            }
            let unknown = lock(&self.mods).iter().find(|m| m.owner == owner).map(ModSettings::unknown_keys).unwrap_or_default();
            report.wrong.extend(unknown);
        }
        if report.done.is_empty() && !refused {
            report.done.push("Settings: nothing changed".to_owned());
        }
        for line in &report.wrong {
            log::warn!("[Weld API] {line}");
        }
        report
    }

    fn reload_mod(&self, server: &Arc<Server>, owner: &'static str, doc: Document<String>) -> Result<Vec<String>, Refused> {
        let (mut news, mut mistakes) = (Vec::new(), Vec::new());
        {
            let mods = lock(&self.mods);
            let Some(m) = mods.iter().find(|m| m.owner == owner) else { return Ok(Vec::new()) };
            for (n, d) in m.declared.iter().enumerate() {
                let (name, hint) = (&d.spec.name, works(&d.spec.name, &d.default));
                match find(&doc, name) {
                    Err((line, e)) => mistakes.push(format!("{}: {e}{hint}", m.place(line))),
                    Ok(Found::Nothing) if d.default != *d.accepted() => news.push(New { n, from_file: None, line: None }),
                    Ok(Found::Value { value, line, written }) if value != *d.accepted() => match d.spec.allows(&value) {
                        Ok(()) => news.push(New { n, from_file: Some(value), line }),
                        Err(e) => mistakes.push(format!("{}: `{name}` is {written}, but {e}{hint}", m.place(line))),
                    },
                    Ok(_) => {}
                }
            }
        }
        if !mistakes.is_empty() {
            // the mod's own check as well, so every mistake is in one list
            if let Err(Refused::Mistakes(more)) = self.check(owner, &news) {
                mistakes.extend(more);
            }
            return Err(Refused::Mistakes(mistakes));
        }
        self.take(server, owner, news, Some(doc))
    }

    /// Asks the mod about new values without changing anything.
    fn check(&self, owner: &'static str, news: &[New]) -> Result<Vec<String>, Refused> {
        self.ask_about(owner, news, false)
    }

    /// The new values as the mod reads them, or its mistakes; with `take`, those that don't wait are in.
    fn ask_about(&self, owner: &'static str, news: &[New], take: bool) -> Result<Vec<String>, Refused> {
        let (values, keeps) = {
            let mods = lock(&self.mods);
            let Some(m) = mods.iter().find(|m| m.owner == owner) else { return Ok(Vec::new()) };
            let value = |new: &New| {
                let d = &m.declared[new.n];
                (new.n, new.from_file.clone().unwrap_or_else(|| d.default.clone()), take && !d.waits())
            };
            (news.iter().map(value).collect::<Vec<_>>(), keeps(m))
        };
        let asked: Vec<_> = values.iter().map(|(n, v, take)| (*n, v, *take)).collect();
        let read = match ask(owner, &keeps, &asked) {
            Answer::Read(read) => read,
            Answer::Off | Answer::Busy => return Err(Refused::Off),
        };
        let mods = lock(&self.mods);
        let Some(m) = mods.iter().find(|m| m.owner == owner) else { return Ok(Vec::new()) };
        let (mut texts, mut mistakes) = (Vec::new(), Vec::new());
        for ((read, new), (_, value, _)) in read.into_iter().zip(news).zip(&values) {
            let d = &m.declared[new.n];
            match read {
                Ok(text) => texts.push(text),
                Err(why) => {
                    let (name, hint) = (&d.spec.name, works(&d.spec.name, &d.default));
                    mistakes.push(format!("{}: `{name}` is {}, which is refused: {why}{hint}", m.place(new.line), shown(value)));
                }
            }
        }
        if mistakes.is_empty() { Ok(texts) } else { Err(Refused::Mistakes(mistakes)) }
    }

    /// New values for one mod: all of them or none, then to players' client parts, then its `on_change` hooks. What changed, in words.
    fn take(&self, server: &Arc<Server>, owner: &'static str, news: Vec<New>, doc: Option<Document<String>>) -> Result<Vec<String>, Refused> {
        let texts = if news.is_empty() { Vec::new() } else { self.ask_about(owner, &news, true)? };
        let (mut lines, mut hooks) = (Vec::new(), Vec::new());
        let to_send = {
            let mut mods = lock(&self.mods);
            let Some(m) = mods.iter_mut().find(|m| m.owner == owner) else { return Ok(lines) };
            let mut now = Vec::new();
            for (new, text) in news.into_iter().zip(texts) {
                let missing = new.from_file.is_none();
                let d = &mut m.declared[new.n];
                d.from_file = new.from_file;
                d.line = new.line;
                if let Some(line) = changed(d, text, &mut hooks) {
                    if !d.waits() {
                        now.push(new.n);
                    }
                    let gone = if missing { " (it's not in the file, so the default)" } else { "" };
                    lines.push(format!("{owner}: {line}{gone}"));
                }
            }
            if let Some(doc) = doc {
                m.file = File::Read(doc);
            }
            synced(m, |n| now.contains(&n))
        };
        if !to_send.is_empty() {
            for world in server.worlds.values() {
                world.players.iter_players(|_, p| {
                    super::messages::send_settings(p, owner, &to_send);
                    true
                });
            }
        }
        for (name, hook) in hooks {
            on_change(server, ModRef::of(owner), &name, &hook);
        }
        Ok(lines)
    }
}

enum Refused {
    Off,
    Mistakes(Vec<String>),
}

fn same(a: &str, b: &str) -> bool {
    a == b || matches!((serde_json::from_str::<Value>(a), serde_json::from_str::<Value>(b)), (Ok(a), Ok(b)) if a == b)
}

/// JSON text as an admin would write it.
pub(crate) fn shown_text(json: &str) -> String {
    serde_json::from_str(json).map_or_else(|_| json.to_owned(), |v| shown(&v))
}

/// Notes a setting's newly read value: what to say, if it differs from the one in use.
fn changed(d: &mut Declared, read: String, hooks: &mut Vec<(String, Hook<ServerHandler>)>) -> Option<String> {
    let name = &d.spec.name;
    let differs = !same(&read, &d.value);
    if d.waits() {
        let before = d.next.take();
        if differs {
            let line = format!("`{name}` will be {} from the next start (now {})", shown_text(&read), shown_text(&d.value));
            d.next = Some(read);
            return Some(line);
        }
        return before.map(|_| format!("`{name}` stays {}", shown_text(&d.value)));
    }
    if !differs {
        return None;
    }
    let line = format!("`{name}` is now {} (was {})", shown_text(&read), shown_text(&d.value));
    d.value = read;
    hooks.extend(d.spec.on_change.clone().map(|h| (name.clone(), h)));
    Some(line)
}

/// What holds a mod's values, to ask without a lock.
struct Keeps {
    /// A package's are `None`: it keeps its own.
    all: Vec<Option<Arc<dyn Keep>>>,
    own: Option<Own>,
}

fn keeps(m: &ModSettings) -> Keeps {
    Keeps { all: m.declared.iter().map(|d| d.keep.clone()).collect(), own: m.own }
}

/// Checks a woven mod's new values, and if none is refused, takes over those marked `true`.
fn check_and_take(values: &[(Arc<dyn Keep>, String, bool)]) -> Vec<Result<String, String>> {
    let read: Vec<_> = values.iter().map(|(keep, json, _)| keep.check(json)).collect();
    if read.iter().all(Result::is_ok) {
        for (keep, json, _) in values.iter().filter(|(_, _, take)| *take) {
            let _ = keep.set(json); // it just passed the same check
        }
    }
    read
}

/// One call into the mod: it checks every value, and if it refuses none, takes over those marked `true`.
fn ask(owner: &'static str, keeps: &Keeps, values: &[(usize, &Value, bool)]) -> Answer {
    let owner = ModRef::of(owner);
    let woven: Option<Vec<_>> = values.iter().map(|(n, v, take)| Some((keeps.all.get(*n)?.clone()?, v.to_string(), *take))).collect();
    // Weld's own aren't a mod's: they can always be changed, also to raise a time limit that's too low
    if let (Some(own), Some(woven)) = (keeps.own, &woven) {
        let read = check_and_take(woven);
        own.publish();
        return Answer::Read(read);
    }
    let run = owner.enter_command("new settings", Limits::from_settings(), |live| {
        let Some(woven) = woven else {
            let values = values.iter().map(|(n, v, take)| (u32::try_from(*n).unwrap_or(u32::MAX), v.to_string(), *take)).collect();
            return super::package::call_apply_settings(live, values);
        };
        Ok(check_and_take(&woven))
    });
    match run {
        CommandRun::Ran(read, _) => Answer::Read(read),
        CommandRun::NotRun if !owner.is_off() => Answer::Busy,
        _ => Answer::Off,
    }
}

/// Runs a setting's `on_change`, timed on its own, and applies its world changes.
fn on_change(server: &Arc<Server>, owner: ModRef, setting: &str, hook: &Hook<ServerHandler>) {
    let ev = ServerEvent { server, owner: owner.id(), tick: super::events_ii::ticks() };
    let run = owner.enter_command(&format!("on_change of `{setting}`"), Limits::from_settings(), |live| match hook {
        Hook::Native(f) => {
            f(&ev);
            Ok(())
        }
        Hook::Wasm(n) => super::package::call_server_event(live, *n, &ev, 3),
    });
    match run {
        CommandRun::Ran((), writes) => writes.apply(owner),
        CommandRun::TooManyChanges(cap) => {
            log::error!("[Weld API] mod `{}`: `on_change` of `{setting}` made over {cap} world changes, so none were made", owner.id());
        }
        CommandRun::NotRun | CommandRun::Failed => {}
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::Cell;
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use steel_registry::Registry;

    use super::super::Registrar;
    use super::super::commands::tests::{PLAIN, Test, notes};
    use super::super::setting::Setting;
    use super::super::settings_file::Settings;
    use super::*;
    use crate::command::execution::ExecutionStop;

    thread_local! {
        pub(super) static LIVE_HERE: Cell<Option<&'static Live>> = const { Cell::new(None) };
    }

    /// Makes `mods` this thread's settings until the guard drops.
    pub(crate) fn live_here(mods: Vec<ModSettings>) -> (&'static Live, impl Drop) {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                LIVE_HERE.set(None);
            }
        }
        let live: &'static Live = Box::leak(Box::new(Live::new(mods)));
        LIVE_HERE.set(Some(live));
        (live, Reset)
    }

    struct Mod<R> {
        owner: &'static str,
        file: PathBuf,
        live: &'static Live,
        t: Test,
        handles: R,
        _here: Box<dyn std::any::Any>,
    }

    /// A server with mod `owner`'s settings, its file holding `text`.
    fn server<R>(owner: &'static str, text: &str, register: impl FnOnce(&mut Registrar<'_>) -> R) -> Mod<R> {
        crate::bootstrap::init_globals();
        let dir = std::env::temp_dir().join(format!("weld-live-{}-{owner}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{owner}.toml"));
        std::fs::write(&file, text).unwrap();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        reg.settings = Settings::in_dir(Some(dir));
        reg.owner = owner;
        let handles = register(&mut reg);
        let mut settings = std::mem::take(&mut reg.settings);
        assert_eq!(settings.mistakes(), Vec::<String>::new());
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        drop(reg);
        let mods = settings.finished();
        for m in &mods {
            m.write_missing().unwrap();
        }
        let (live, here) = live_here(mods);
        let t = Test::new(owner, Vec::new(), &[]).unwrap();
        Mod { owner, file, live, t, handles, _here: Box::new(here) }
    }

    impl<R> Mod<R> {
        fn text(&self) -> String {
            std::fs::read_to_string(&self.file).unwrap()
        }
        fn write(&self, text: &str) {
            std::fs::write(&self.file, text).unwrap();
        }
        fn tick(&self) {
            let _in = self.t.runtime.enter();
            self.live.tick(&self.t.server);
        }
        /// Runs a job to its end, a tick at a time.
        fn wait(&self, mut told: oneshot::Receiver<Report>) -> Report {
            let start = Instant::now();
            loop {
                self.tick();
                match told.try_recv() {
                    Ok(report) => return report,
                    Err(TryRecvError::Empty) if start.elapsed() < Duration::from_secs(10) => std::thread::sleep(Duration::from_millis(2)),
                    Err(e) => panic!("the job never ended: {e}"),
                }
            }
        }
        fn begin(&self, name: &str, new: impl Into<Value>) -> oneshot::Receiver<Report> {
            let _in = self.t.runtime.enter();
            self.live.set(self.owner, name, Some(new.into())).unwrap()
        }
        fn set(&self, name: &str, new: impl Into<Value>) -> Report {
            self.wait(self.begin(name, new))
        }
        fn begin_reload(&self) -> oneshot::Receiver<Report> {
            let _in = self.t.runtime.enter();
            self.live.start(Work::Reload)
        }
        fn reload(&self) -> Report {
            self.wait(self.begin_reload())
        }
    }

    fn counted(count: &Arc<AtomicU32>) -> impl Fn(&ServerEvent<'_>, i32) + Send + Sync + 'static {
        let count = Arc::clone(count);
        move |_, _| {
            count.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Bugs E2, E6 and E8: a `set` is in the file and in use after a tick's end, never before; only its line differs;
    /// a start setting waits, and setting it back stops the waiting.
    #[test]
    fn a_set_goes_in_at_the_end_of_a_tick() {
        let count = Arc::new(AtomicU32::new(0));
        let m = server("live_set", "# mine\r\nradius = 3   # near\r\nold = 1\r\n", |reg| {
            let radius = reg.setting("radius", 8).range(1, 16).on_change(counted(&count)).register();
            let start = reg.setting("start", 60).register();
            let _ = start.get();
            (radius, start)
        });
        let (radius, start) = m.handles;
        let before = m.text();
        let told = m.begin("radius", 12);
        let written = Instant::now();
        while m.text() == before && written.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(radius.get(), 3, "written, but no tick has ended");
        assert_eq!(m.wait(told).done, ["live_set: `radius` is now 12 (was 3)"]);
        assert_eq!((radius.get(), count.load(Ordering::SeqCst)), (12, 1));
        assert_eq!(m.text(), before.replace("radius = 3 ", "radius = 12 "));

        assert_eq!(m.set("radius", 12).done, ["live_set: `radius` is that already"]);
        assert_eq!(count.load(Ordering::SeqCst), 1, "no change, no on_change");
        assert_eq!(m.set("start", 200).done, ["live_set: `start` will be 200 from the next start (now 60)"]);
        assert_eq!(start.get(), 60);
        assert_eq!(m.reload().done, ["Settings: nothing changed"]);
        assert_eq!(m.set("start", 60).done, ["live_set: `start` stays 60"]);
        assert!(m.live.set("live_set", "radius", Some(99.into())).unwrap_err().contains("it must be a whole number from 1 to 16"));
        assert!(m.live.set("live_set", "nope", None).unwrap_err().contains("no setting `nope`"));

        // a file that can't be written: nothing changes
        std::fs::create_dir(m.file.with_extension("toml.new")).unwrap();
        let report = m.set("radius", 5);
        assert!(report.done.is_empty() && report.wrong[0].starts_with("Nothing changed: couldn't write"), "{report:?}");
        assert_eq!(radius.get(), 12);
        std::fs::remove_dir(m.file.with_extension("toml.new")).unwrap();
        // one that isn't TOML any more is left alone
        m.write("radius = [\n");
        assert!(m.set("radius", 5).wrong[0].contains("isn't valid TOML"));
        assert_eq!((radius.get(), m.text().as_str()), (12, "radius = [\n"));
        // one that's gone is made again, with what the server has
        std::fs::remove_file(&m.file).unwrap();
        assert_eq!(m.set("start", 90).wrong, Vec::<String>::new());
        assert!(m.text().contains("radius = 12\n") && m.text().contains("start = 90\n"), "{}", m.text());
    }

    /// Bugs E7 and E11: a mod's changes go in together or not at all; a half-saved or missing file changes nothing.
    #[test]
    fn a_reload_takes_all_of_a_mods_changes_or_none() {
        let count = Arc::new(AtomicU32::new(0));
        let m = server("live_reload", "a = 1\nb = 1\n", |reg| {
            let a: Setting<i32> = reg.setting("a", 0).range(0, 9).on_change(counted(&count)).register();
            let b = reg.setting("b", 0).check(|n| if *n == 5 { Err("no fives".into()) } else { Ok(()) }).on_change(counted(&count)).register();
            (a, b)
        });
        let now = || (m.handles.0.get(), m.handles.1.get());
        m.write("a = 2\nb = 5\n");
        let report = m.reload();
        assert!(report.done.is_empty() && report.wrong[0].contains("live_reload.toml, line 2: `b` is 5, which is refused: no fives"), "{report:?}");
        assert_eq!(now(), (1, 1));
        m.write("a = 10\nb = 5\n");
        assert_eq!(m.reload().wrong.len(), 3, "both mistakes, and that nothing changed");
        for (text, want) in [("a = 2\nb = [", "isn't valid TOML"), ("", "")] {
            if text.is_empty() { std::fs::remove_file(&m.file).unwrap() } else { m.write(text) }
            let report = m.reload();
            assert!(report.done.is_empty() && report.wrong[0].contains(if want.is_empty() { "is gone" } else { want }), "{report:?}");
            assert_eq!(now(), (1, 1));
        }
        assert_eq!(count.load(Ordering::SeqCst), 0);
        m.write("b = 3\nc = 1\n");
        let report = m.reload();
        assert_eq!(report.done, ["live_reload: `a` is now 0 (was 1) (it's not in the file, so the default)", "live_reload: `b` is now 3 (was 1)"]);
        assert!(report.wrong.len() == 1 && report.wrong[0].contains("line 2: `c` isn't a setting"), "{report:?}");
        assert_eq!((now(), count.load(Ordering::SeqCst)), ((0, 3), 2));
    }

    /// Bug E10: several changes at once each see the one before; nobody waiting for them makes no difference.
    #[test]
    fn changes_at_once_take_turns() {
        let m = server("live_turns", "", |reg| (reg.setting("a", 0).register(), reg.setting("b", 0).register()));
        drop(m.begin("a", 1));
        drop(m.begin("b", 2));
        let reload = m.begin_reload();
        let last = m.begin("a", 3);
        assert_eq!(m.wait(reload).done, ["Settings: nothing changed"]);
        assert_eq!((m.handles.0.get(), m.handles.1.get()), (1, 2));
        assert_eq!(m.wait(last).done, ["live_turns: `a` is now 3 (was 1)"]);
        assert!(m.text().contains("a = 3") && m.text().contains("b = 2"), "{}", m.text());
    }

    /// Bug E18: a file older than the struct is no change, however often it's read.
    #[test]
    fn an_old_struct_in_the_file_is_no_change() {
        #[derive(Clone, serde::Serialize, serde::Deserialize)]
        struct Limits { most: i32, name: String }
        let count = Arc::new(AtomicU32::new(0));
        let hits = Arc::clone(&count);
        let m = server("live_struct", "limits = { most = 9 } # few\nf = 8\n", move |reg| {
            reg.setting("f", 1.5).register();
            reg.setting("limits", Limits { most: 5, name: "x".into() }).on_change(move |_, _| { hits.fetch_add(1, Ordering::SeqCst); }).register()
        });
        m.write("f = 8.0\nlimits = { most = 9, name = \"x\" }\n");
        assert_eq!(m.reload().done, ["Settings: nothing changed"]);
        assert_eq!(count.load(Ordering::SeqCst), 0);
        assert_eq!(m.set("limits", serde_json::json!({ "most": 4 })).done.len(), 1);
        assert_eq!((m.handles.with(|l| (l.most, l.name.clone())), count.load(Ordering::SeqCst)), ((4, "x".into()), 1));
        assert!(m.text().contains("limits = { most = 4 }"), "{}", m.text());
    }

    /// Bugs E17 and E21: a slow `on_change` isn't a stuck mod, too many world changes are dropped, and a mod that's
    /// switched off keeps its values while its file can be changed.
    #[test]
    fn a_slow_hook_is_fine_and_a_mod_thats_off_is_told() {
        use super::super::hooks::{Pos, State};
        let m = server("live_slow", "", |reg| {
            reg.setting("many", 0).on_change(|ev, n| {
                let dimension = ev.server.worlds.keys().next().unwrap().to_string();
                let world = ev.world(&dimension).unwrap();
                for i in 0..n {
                    world.set_block(Pos { x: 0, y: 64, z: 0 }, State::of("minecraft:stone").filter(|_| i >= 0).unwrap());
                }
            }).register();
            reg.setting("slow", 0).on_change(|_, _| std::thread::sleep(Duration::from_millis(100))).register()
        });
        let owner = ModRef::of("live_slow");
        for i in 1..=8 {
            assert!(m.set("slow", i).wrong.is_empty());
        }
        assert!(m.set("many", 5000).wrong.is_empty());
        assert!(!owner.is_off());
        owner.call("breaks", || panic!("on purpose"));
        assert!(owner.is_off());
        assert!(m.set("slow", 9).wrong[0].starts_with("Saved, but not in use: live_slow is switched off"));
        assert!(m.text().contains("slow = 9"));
        assert_eq!(m.handles.get(), 8);
        assert!(m.reload().wrong[0].contains("switched off"));
    }

    /// Bugs E12 and E14: a joining player's client part gets the synced settings, before the mod's own join hook; a
    /// change goes to everyone who has the part; one that isn't synced, or waits, never leaves the server.
    #[test]
    fn synced_settings_go_to_players_with_the_client_part() {
        use super::super::messages::tests::{SENT, WITH_PART, read_settings};
        WITH_PART.set(Some("live_synced"));
        let m = server("live_synced", "sparkle = false\n", |reg| {
            reg.setting("sparkle", true).synced().register();
            reg.setting("secret", 1).register();
            reg.setting("long", String::new()).synced().register();
            let start = reg.setting("start", 5).synced().register();
            let _ = start.get();
        });
        let sent = || SENT.take().into_iter().map(|(to, body)| (to, read_settings(&body))).collect::<Vec<_>>();
        let message = |values: &[(&str, &str)]| {
            ("live_synced".to_owned(), values.iter().map(|(n, v)| ((*n).to_owned(), (*v).to_owned())).collect::<Vec<_>>())
        };
        let (op, plain) = (m.t.join_op(), m.t.join(PLAIN, "Plain"));
        let op_id = op.gameprofile.id();
        super::super::menus::mark_with_client(op_id);
        for p in [&op, &plain] {
            super::super::events::player_joined_event::<_, _, _, ()>(&(), &p, &(), &());
        }
        assert_eq!(sent(), [(op_id, message(&[("sparkle", "false"), ("long", "\"\""), ("start", "5")]))], "not to one without Weld Client");

        assert_eq!(m.set("sparkle", true).wrong, Vec::<String>::new());
        assert_eq!(sent(), [(op_id, message(&[("sparkle", "true")]))], "only what changed");
        for (name, new) in [("sparkle", Value::Bool(true)), ("secret", 2.into()), ("start", 9.into())] {
            assert_eq!(m.set(name, new).wrong, Vec::<String>::new());
            assert_eq!(sent(), [], "{name}: the same value, not synced, or waiting");
        }
        let long = "x".repeat(30_000);
        assert!(m.live.set("live_synced", "long", Some(long.into())).unwrap_err().contains("sent to players"));
        m.write("sparkle = false\nsecret = 3\nlong = \"y\"\nstart = 9\n");
        assert!(m.reload().wrong.is_empty());
        assert_eq!(sent(), [(op_id, message(&[("sparkle", "false"), ("long", "\"y\"")]))]);
        super::super::menus::forget_player(op_id);
        assert_eq!(m.set("sparkle", true).wrong, Vec::<String>::new());
        assert_eq!(sent(), []);
    }

    /// Bug E16: Weld's own settings mean what they did (a file from before, all nine changed), already count while mods
    /// register, and change live; the two for the start wait.
    #[test]
    fn welds_own_settings_change_live() {
        use super::super::companion::{Settings, declare, settings};
        use super::super::hooks::OnFailure;
        use super::super::question::MissingMods;
        let before = "# Weld Client\nrequire_companion = false\n\n# told\ninstall_message = \"Get {link}\"\ninstall_link = \"https://x\"\n\
                      on_mod_failure = \"disable\"\ntick_budget_ms = 30\ntick_limit_ms = 2000\nover_budget_ticks = 50\n\
                      missing_mods = \"remove\"\nremove_mod_data = true\n";
        let want = Settings {
            require_companion: false,
            install_message: "Get {link}".into(),
            install_link: "https://x".into(),
            on_mod_failure: OnFailure::Disable,
            tick_budget_ms: 30,
            tick_limit_ms: 2000,
            over_budget_ticks: 50,
            missing_mods: MissingMods::Remove,
            remove_mod_data: true,
        };
        let m = server("weld_api", before, |reg| {
            declare(reg);
            assert_eq!(*settings(), want, "while mods register");
        });
        assert_eq!(m.text(), before, "nothing to add");
        assert_eq!(*settings(), want);

        assert_eq!(m.set("install_message", "Hi, get {link}").done, ["weld_api: `install_message` is now \"Hi, get {link}\" (was \"Get {link}\")"]);
        assert_eq!(settings().install_message, "Hi, get {link}");
        assert!(m.live.set("weld_api", "tick_limit_ms", Some(1.into())).unwrap_err().contains("50 to 600000"));
        assert!(m.set("tick_limit_ms", 3000).wrong.is_empty());
        assert_eq!(Limits::from_settings().limit, Duration::from_secs(3));
        assert!(m.live.set("weld_api", "on_mod_failure", Some("ignore".into())).unwrap_err().contains("one of \"stop\", \"disable\""));
        assert_eq!(m.set("missing_mods", "ask").done, ["weld_api: `missing_mods` will be \"ask\" from the next start (now \"remove\")"]);
        assert_eq!(settings().missing_mods, MissingMods::Remove);

        m.write("require_companion = true\non_mod_failure = \"stop\"\n");
        assert!(m.reload().wrong.is_empty());
        let now = Settings { missing_mods: MissingMods::Remove, remove_mod_data: true, ..Settings::default() };
        assert_eq!(*settings(), now, "all others back to their defaults, the start's two wait");
    }

    /// Bug E1 for Weld's own file: a typo is a mistake with its line, and the other values stay the file's.
    #[test]
    fn a_typo_in_welds_own_file_is_only_that() {
        use super::super::companion::{declare, settings};
        use super::super::question::MissingMods;
        crate::bootstrap::init_globals();
        let dir = std::env::temp_dir().join(format!("weld-own-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("weld_api.toml"), "missing_mods = \"remove\"\non_mod_failure = \"ignore\"\n").unwrap();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        reg.settings = Settings::in_dir(Some(dir));
        declare(&mut reg);
        let mistakes = reg.settings.mistakes();
        assert!(mistakes.len() == 1 && mistakes[0].contains("weld_api.toml, line 2: `on_mod_failure` is \"ignore\", but must be one of"), "{mistakes:?}");
        assert_eq!(settings().missing_mods, MissingMods::Remove);
    }

    /// `/weld config` and `/reload` as they're typed, for ops only (bug E20: absent without settings).
    #[test]
    fn the_command_shows_and_changes_settings() {
        let m = server("live_cmd", "", |reg| {
            let radius = reg.setting("sense.radius", 8).range(1, 16).help("How far.").register();
            let mode = reg.setting("mode", "ask".to_owned()).one_of(["ask", "stop now"]).register();
            let list = reg.setting("list", vec![1, 2]).register();
            reg.setting("on", true).register();
            (radius, mode, list)
        });
        let (op, plain) = (m.t.join_op(), m.t.join(PLAIN, "Plain"));
        let op = m.t.player(&op);
        assert!(m.t.run(&m.t.player(&plain), "weld config").is_err(), "ops only");
        // The same command, and the one part of it that's for everyone (step9k.md).
        for (command, everyone) in [("weld worn", true), ("weld worn of Plain", false), ("weld worn of Plain clear ring", false), ("weld locate biome x", false)] {
            assert_eq!(m.t.run(&m.t.player(&plain), command).is_ok(), everyone, "{command}");
        }
        let run = |command: &str| {
            let (mut execution, mut stop) = m.t.start(&op, command).unwrap();
            let start = Instant::now();
            while matches!(stop, ExecutionStop::Suspended) {
                assert!(start.elapsed() < Duration::from_secs(10), "{command} never ended");
                m.tick();
                std::thread::sleep(Duration::from_millis(2));
                stop = execution.poll_suspension();
            }
            notes()
        };
        assert_eq!(run("weld config"), ["Mods with settings: live_cmd (4). See one's with /weld config <mod>"]);
        assert_eq!(run("weld config live_cmd"), ["Settings of live_cmd:", "  sense.radius = 8", "  mode = \"ask\"", "  list = [1, 2]", "  on = true"]);
        assert_eq!(run("weld config live_cmd sense.radius"), ["sense.radius = 8", "  How far.", "  1 to 16. Default: 8."]);
        assert_eq!(run("weld config live_cmd sense.radius set 12"), ["live_cmd: `sense.radius` is now 12 (was 8)"]);
        assert_eq!(run("weld config live_cmd mode set stop now"), ["live_cmd: `mode` is now \"stop now\" (was \"ask\")"]);
        assert_eq!(run("weld config live_cmd mode set \"ask\"").len(), 1);
        assert_eq!(run("weld config live_cmd list set [4, 5, 6]"), ["live_cmd: `list` is now [4, 5, 6] (was [1, 2])"]);
        assert_eq!((m.handles.0.get(), m.handles.1.get().as_str(), m.handles.2.get()), (12, "ask", vec![4, 5, 6]));
        assert_eq!(run("weld config live_cmd sense.radius reset"), ["live_cmd: `sense.radius` is now 8 (was 12)"]);
        for (command, want) in [("sense.radius set 99", "must be a whole number from 1 to 16"), ("mode set maybe", "must be one of"), ("on set 3", "expected a boolean")] {
            let said = run(&format!("weld config live_cmd {command}"));
            assert!(said.len() == 1 && said[0].starts_with("red: ") && said[0].contains(want), "{said:?}");
        }
        assert_eq!(run("weld config live_cmd on set [1"), Vec::<String>::new(), "SteelMC says why");
        assert_eq!(m.t.suggestions(&op, "weld config live_cmd se"), ["sense.radius"]);
        assert_eq!(m.t.suggestions(&op, "weld config live_cmd mode set "), ["ask", "stop now"]);
        assert_eq!(m.t.suggestions(&op, "weld config live_cmd on set "), ["false", "true"]);

        m.write("on = false\n");
        let _ = m.t.start(&op, "reload").unwrap();
        let start = Instant::now();
        let mut said = Vec::new();
        while said.len() < 2 && start.elapsed() < Duration::from_secs(10) {
            m.tick();
            m.t.runtime.block_on(async { tokio::time::sleep(Duration::from_millis(5)).await });
            said.extend(notes());
        }
        assert_eq!(said, ["live_cmd: `list` is now [1, 2] (was [4, 5, 6]) (it's not in the file, so the default)", "live_cmd: `on` is now false (was true)"]);
        assert!(Path::new(&m.file).exists());

        LIVE_HERE.set(None);
        let without = Test::new("live_cmd_none", Vec::new(), &[]).unwrap();
        assert!(without.run(&without.console(), "weld config").is_err());
    }
}
