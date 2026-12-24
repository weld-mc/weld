//! "Require the companion" (design, phase2 §3, "Weld Client v1"): the messages of the handshake
//! between the server and Weld Client, and the settings. The connection code that sends them lives
//! in `steel_login::weld` (inserted into steel-login, which this crate can't reach); it calls the
//! functions here.
//!
//! ```text
//! server: … registries, tags, weld:hello, ping            (instead of finishing configuration)
//! Weld Client: weld:hello_reply (sent inside its receiver, so always before its pong)
//! plain client: drops weld:hello, answers the ping        → kicked with the install message
//! ```
//!
//! Payloads are written raw (the rest of the packet), like vanilla's, with Minecraft's VarInts and
//! strings, so Weld Client reads them with a plain `FriendlyByteBuf`.

use std::io::{self, Cursor, Read as _, Write as _};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};
use std::time::Duration;

use steel_utils::codec::VarInt;
use steel_utils::serial::{ReadFrom as _, WriteTo as _};

use super::Registrar;
use super::bundle::Bundle;
use super::hooks::OnFailure;
use super::question::MissingMods;
use super::setting::{Setting, not_registering};

/// The handshake's own version: both sides must speak the same one.
pub const PROTOCOL: i32 = 1;
/// Channels (namespace `weld`).
pub const HELLO: &str = "hello";
pub const HELLO_REPLY: &str = "hello_reply";
pub const BUNDLE: &str = "bundle";
pub const BUNDLE_END: &str = "bundle_end";
/// Bundle bytes per `weld:bundle` payload (vanilla's clientbound limit is 1 MiB).
pub const CHUNK: usize = 512 * 1024;
/// Vanilla's serverbound payload limit: a longer reply is refused.
pub const MAX_REPLY: usize = 32_767;

/// Weld's own settings, from `config/weld/weld_api.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub require_companion: bool,
    pub install_message: String,
    pub install_link: String,
    /// What happens when a mod fails while the server runs (see `hooks`).
    pub on_mod_failure: OnFailure,
    /// Each mod's time in its hooks per tick, in milliseconds: over it, a warning (see `hooks`).
    pub tick_budget_ms: u64,
    /// Over this in one tick: a failure.
    pub tick_limit_ms: u64,
    /// Over the budget this many ticks in a row: a failure.
    pub over_budget_ticks: u32,
    /// What the start does when the world has content this server no longer has (see `question`).
    pub missing_mods: MissingMods,
    /// Whether a removed mod's saved data goes too, without asking (see `question`).
    pub remove_mod_data: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            require_companion: true,
            install_message: "This server needs Weld Client, a mod for Minecraft (Fabric) that shows its blocks and items. \
                              Install it from {link}"
                .to_owned(),
            install_link: "https://github.com/weld-mc/weld-client".to_owned(),
            on_mod_failure: OnFailure::default(),
            tick_budget_ms: 20,
            tick_limit_ms: 1000,
            over_budget_ticks: 100,
            missing_mods: MissingMods::default(),
            remove_mod_data: false,
        }
    }
}

/// The settings in use. The defaults until registration declared them (a world tool that builds no registry).
struct Now {
    all: RwLock<Arc<Settings>>,
    /// The three every hook call reads, on their own: worlds tick side by side, and a lock and a count shared by all of them cost each
    /// more than the rest of a small call.
    budget: AtomicU64,
    limit: AtomicU64,
    ticks: AtomicU32,
}

impl Default for Now {
    fn default() -> Self {
        let now = Self { all: RwLock::default(), budget: AtomicU64::new(0), limit: AtomicU64::new(0), ticks: AtomicU32::new(0) };
        now.set(Settings::default());
        now
    }
}

impl Now {
    fn set(&self, settings: Settings) {
        // First, so two at once can't leave the numbers of one with the rest of the other.
        let mut all = self.all.write().unwrap_or_else(PoisonError::into_inner);
        self.budget.store(settings.tick_budget_ms, Ordering::Relaxed);
        self.limit.store(settings.tick_limit_ms, Ordering::Relaxed);
        self.ticks.store(settings.over_budget_ticks, Ordering::Relaxed);
        *all = Arc::new(settings);
    }
}

#[cfg(not(test))]
static NOW: LazyLock<Now> = LazyLock::new(Now::default);
// SteelMC's tests share a process: a test that changes the settings changes them for itself.
#[cfg(test)]
thread_local! {
    static NOW: Now = Now::default();
}

fn now<R>(read: impl FnOnce(&Now) -> R) -> R {
    #[cfg(not(test))]
    return read(&NOW);
    #[cfg(test)]
    NOW.with(read)
}

/// Weld's own settings as they are now: read them again rather than keeping them, since an admin can change them.
#[must_use]
pub fn settings() -> Arc<Settings> {
    now(|now| Arc::clone(&now.all.read().unwrap_or_else(PoisonError::into_inner)))
}

/// `tick_budget_ms`, `tick_limit_ms` and `over_budget_ticks` as they are now, for every hook call.
pub(crate) fn limits() -> (u64, u64, u32) {
    now(|now| (now.budget.load(Ordering::Relaxed), now.limit.load(Ordering::Relaxed), now.ticks.load(Ordering::Relaxed)))
}

/// Weld's own settings as declared, like any mod's.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Own {
    require_companion: Setting<bool>,
    install_message: Setting<String>,
    install_link: Setting<String>,
    on_mod_failure: Setting<OnFailure>,
    tick_budget_ms: Setting<u64>,
    tick_limit_ms: Setting<u64>,
    over_budget_ticks: Setting<u32>,
    missing_mods: Setting<MissingMods>,
    remove_mod_data: Setting<bool>,
}

impl Own {
    /// Puts the values in use, all at once.
    pub(crate) fn publish(&self) {
        // Weld's own reads: they don't make a setting one that waits for a restart
        let new = not_registering(|| Settings {
            require_companion: self.require_companion.get(),
            install_message: self.install_message.get(),
            install_link: self.install_link.get(),
            on_mod_failure: self.on_mod_failure.get(),
            tick_budget_ms: self.tick_budget_ms.get(),
            tick_limit_ms: self.tick_limit_ms.get(),
            over_budget_ticks: self.over_budget_ticks.get(),
            missing_mods: self.missing_mods.get(),
            remove_mod_data: self.remove_mod_data.get(),
        });
        now(|now| now.set(new));
    }
}

/// Declares and reads Weld's own settings: first in the registration, since the time limits count while packages
/// register.
pub(crate) fn declare(reg: &mut Registrar<'_>) {
    reg.owner = super::weld::ID;
    let d = Settings::default();
    let own = Own {
        require_companion: reg
            .setting("require_companion", d.require_companion)
            .help("Refuse players without Weld Client, the client mod that shows this server's blocks and items (they'd see\nunknown ones otherwise).")
            .register(),
        install_message: reg
            .setting("install_message", d.install_message)
            .help("What a player without Weld Client is told. {link} becomes the link below.")
            .register(),
        install_link: reg.setting("install_link", d.install_link).help("Where players get Weld Client.").register(),
        on_mod_failure: reg
            .setting("on_mod_failure", d.on_mod_failure)
            .names(&["stop", "disable"])
            .help(
                "When a WebAssembly mod fails while the server runs (a crash in its code, or it runs too long):\n\
                 \"stop\": everyone online is told, the world is saved and the server shuts down cleanly (a server with a\n\
                 \u{20}       mod missing halfway confuses players). The next start runs the mod again.\n\
                 \"disable\": only that mod is switched off until the server restarts; ops are told in chat.\n\
                 (A crash in a woven mod, compiled into the server, stops the server at once, without saving.)",
            )
            .register(),
        tick_budget_ms: reg
            .setting("tick_budget_ms", d.tick_budget_ms)
            .range(1, 60_000)
            .help(
                "A mod's hooks over this many ms in one tick (a tick is 50 ms): a warning in the log, at most once a minute\n\
                 per mod. The clock also counts pauses of a busy machine, so one slow tick is only a warning.",
            )
            .register(),
        tick_limit_ms: reg
            .setting("tick_limit_ms", d.tick_limit_ms)
            .range(50, 600_000)
            .help(
                "Over this many ms in one tick: a failure (the mod is stuck), handled as on_mod_failure says. A woven mod's\n\
                 hook can't be stopped midway: it finishes first.",
            )
            .register(),
        over_budget_ticks: reg
            .setting("over_budget_ticks", d.over_budget_ticks)
            .range(1, 1_000_000)
            .help("Over tick_budget_ms this many ticks in a row: a failure (100 ticks is 5 seconds).")
            .register(),
        missing_mods: reg
            .setting("missing_mods", d.missing_mods)
            .names(&["ask", "remove", "stop"])
            .help(
                "When the world has blocks or items this server doesn't have any more (a mod was removed, or no longer makes\n\
                 something), at the start:\n\
                 \"ask\": scan the world, say where it is, and ask on the console (yes removes it, no stops).\n\
                 \"remove\": scan and remove it without asking (for a server with no one at the console).\n\
                 \"stop\": stop the start; the world isn't touched.\n\
                 Removing makes its blocks air and its items disappear, only in the files that hold them, after backing those\n\
                 files up to the `backups` folder next to the save. A lost block property can't be removed: that always stops.",
            )
            .needs_restart()
            .register(),
        remove_mod_data: reg
            .setting("remove_mod_data", d.remove_mod_data)
            .help(
                "A removed mod's saved data (what it kept per player, world, chunk or block) is kept, so re-adding the mod\n\
                 finds it again. The question above offers \"all\" to delete it too; true deletes it with every removal, also\n\
                 with \"remove\" (after a backup to the `backups` folder). Data a mod left without any blocks or items is\n\
                 deleted by `weld steel world forget <saves folder> <mod>`.",
            )
            .needs_restart()
            .register(),
    };
    own.publish();
    reg.settings.of(super::weld::ID).own = Some(own);
}

/// Whether a player needs Weld Client to join: as the setting says, and always with mods' mobs, whose numbers other games don't
/// know. (The start refuses the two together, but the setting can be changed while the server runs.)
#[must_use]
pub fn required() -> bool {
    settings().require_companion || super::registered().is_some_and(|r| !r.mobs.is_empty())
}

/// The message a player without Weld Client sees.
#[must_use]
pub fn install_message(s: &Settings) -> String {
    s.install_message.replace("{link}", &s.install_link)
}

/// `weld:hello`: what the client must have to join.
#[must_use]
pub fn hello(bundle: &Bundle) -> Vec<u8> {
    let mut out = Vec::new();
    write_varint(&mut out, PROTOCOL);
    write_varint(&mut out, i32::try_from(bundle.format).unwrap_or(i32::MAX));
    out.extend_from_slice(&bundle.sha256);
    write_varint(&mut out, i32::try_from(bundle.bytes.len()).unwrap_or(i32::MAX));
    write_string(&mut out, steel_utils::MC_VERSION);
    out
}

/// What Weld Client says about the server's bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Its active bundle is this one and registered cleanly: it can play.
    Ready,
    /// It has the bundle, but another one is active: it switches and leaves to restart.
    Cached,
    /// It doesn't have the bundle: send it.
    Need,
    /// It can't use this server's content; the reason says why.
    Mismatch(String),
}

/// `weld:hello_reply`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub protocol: i32,
    pub client_version: String,
    pub status: Status,
}

/// Reads a `weld:hello_reply` payload.
///
/// # Errors
/// When it's too long, cut short, has an unknown status or trailing bytes.
pub fn read_reply(bytes: &[u8]) -> io::Result<Reply> {
    if bytes.len() > MAX_REPLY {
        return Err(io::Error::other("reply too long"));
    }
    let mut data = Cursor::new(bytes);
    let protocol = read_varint(&mut data)?;
    let client_version = read_string(&mut data, 64)?;
    let status = match read_varint(&mut data)? {
        0 => Status::Ready,
        1 => Status::Cached,
        2 => Status::Need,
        3 => Status::Mismatch(read_string(&mut data, 1024)?),
        other => return Err(io::Error::other(format!("unknown status {other}"))),
    };
    if data.position() != bytes.len() as u64 {
        return Err(io::Error::other("trailing bytes"));
    }
    Ok(Reply { protocol, client_version, status })
}

/// The `weld:bundle` payloads: each the offset, then up to [`CHUNK`] bytes.
#[must_use]
pub fn bundle_chunks(bundle: &Bundle) -> Vec<Vec<u8>> {
    bundle
        .bytes
        .chunks(CHUNK)
        .enumerate()
        .map(|(i, part)| {
            let mut out = Vec::with_capacity(part.len() + 5);
            write_varint(&mut out, i32::try_from(i * CHUNK).unwrap_or(i32::MAX));
            out.extend_from_slice(part);
            out
        })
        .collect()
}

/// How long a download may take: generous for slow connections (64 KiB/s), at least 30 seconds.
#[must_use]
pub fn download_time_limit(bundle: &Bundle) -> Duration {
    Duration::from_secs(30 + (bundle.bytes.len() / (64 * 1024)) as u64)
}

/// A custom payload's packet body: the channel, then the payload as the rest of the packet.
#[must_use]
pub fn custom_payload(channel: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + channel.len() + 8);
    write_string(&mut out, &format!("weld:{channel}"));
    out.extend_from_slice(payload);
    out
}

fn write_varint(out: &mut Vec<u8>, v: i32) {
    let _ = VarInt(v).write(out);
}

fn write_string(out: &mut Vec<u8>, s: &str) {
    write_varint(out, i32::try_from(s.len()).unwrap_or(i32::MAX));
    let _ = out.write_all(s.as_bytes());
}

fn read_varint(data: &mut Cursor<&[u8]>) -> io::Result<i32> {
    Ok(VarInt::read(data)?.0)
}

fn read_string(data: &mut Cursor<&[u8]>, max: usize) -> io::Result<String> {
    let len = usize::try_from(read_varint(data)?).map_err(|_| io::Error::other("negative length"))?;
    if len > max * 4 {
        return Err(io::Error::other("string too long"));
    }
    let mut bytes = vec![0; len];
    data.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| io::Error::other("not UTF-8"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// What reading the limits costs when worlds tick side by side, from the whole settings and on their own. (A test has settings of
    /// its own on each thread; a server's are shared, as here.)
    pub(crate) fn limits_timing() {
        const N: u32 = 1_000_000;
        static SHARED: LazyLock<Now> = LazyLock::new(Now::default);
        let time = |threads: u32, f: fn()| {
            let start = std::time::Instant::now();
            std::thread::scope(|s| (0..threads).for_each(|_| _ = s.spawn(|| (0..N).for_each(|_| f()))));
            start.elapsed().as_nanos() as f64 / f64::from(N)
        };
        for threads in [1, 3] {
            let whole = time(threads, || _ = std::hint::black_box(Arc::clone(&SHARED.all.read().unwrap())));
            let own = time(threads, || _ = std::hint::black_box((SHARED.budget.load(Ordering::Relaxed), SHARED.limit.load(Ordering::Relaxed))));
            println!("part: the limits, {threads} world(s) at once: {whole:.1} ns from the settings, {own:.1} ns on their own");
        }
    }

    fn bundle(size: usize) -> Bundle {
        Bundle { bytes: (0..size).map(|i| i as u8).collect(), sha256: [7; 32], format: 3 }
    }

    #[test]
    fn hello_is_laid_out_the_way_a_friendly_byte_buf_reads_it() {
        let hello = hello(&bundle(300));
        let mc = steel_utils::MC_VERSION;
        let mut expected = vec![1, 3]; // protocol, bundle format (VarInts)
        expected.extend([7; 32]); // sha256
        expected.extend([0xAC, 0x02]); // size 300 as a VarInt
        expected.push(u8::try_from(mc.len()).unwrap());
        expected.extend(mc.as_bytes());
        assert_eq!(hello, expected);
    }

    #[test]
    fn a_custom_payload_has_no_length_prefix_before_its_payload() {
        // Unlike SteelMC's CCustomPayload, which prefixes the payload with its length.
        let body = custom_payload("hello", &[1, 2, 3]);
        assert_eq!(body, [&[10][..], b"weld:hello", &[1, 2, 3]].concat());
    }

    #[test]
    fn replies_are_read_strictly() {
        let reply = |status: &[u8]| [&[1, 5][..], b"0.1.0", status].concat();
        let ready = read_reply(&reply(&[0])).unwrap();
        assert_eq!(ready, Reply { protocol: 1, client_version: "0.1.0".into(), status: Status::Ready });
        assert_eq!(read_reply(&reply(&[2])).unwrap().status, Status::Need);
        let mismatch = read_reply(&reply(&[3, 3, b'o', b'l', b'd'])).unwrap();
        assert_eq!(mismatch.status, Status::Mismatch("old".into()));

        assert!(read_reply(&reply(&[9])).is_err(), "unknown status");
        assert!(read_reply(&reply(&[0, 0])).is_err(), "trailing bytes");
        assert!(read_reply(&reply(&[3, 5, b'o'])).is_err(), "cut short");
        assert!(read_reply(&vec![0; MAX_REPLY + 1]).is_err(), "over vanilla's limit");
    }

    #[test]
    fn chunks_stay_under_vanillas_payload_limit_and_cover_the_bundle() {
        let b = bundle(CHUNK * 2 + 10);
        let chunks = bundle_chunks(&b);
        assert_eq!(chunks.len(), 3);
        let channel_and_header = 16;
        assert!(chunks.iter().all(|c| c.len() + channel_and_header < 1_048_576));
        let mut rebuilt = Vec::new();
        for c in &chunks {
            let mut data = Cursor::new(c.as_slice());
            assert_eq!(read_varint(&mut data).unwrap() as usize, rebuilt.len());
            rebuilt.extend_from_slice(&c[data.position() as usize..]);
        }
        assert_eq!(rebuilt, b.bytes);
    }

    #[test]
    fn the_install_message_names_the_link() {
        let s = Settings { install_message: "Get it at {link}".into(), install_link: "https://x".into(), ..Settings::default() };
        assert_eq!(install_message(&s), "Get it at https://x");
    }
}
