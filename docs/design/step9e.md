# 9e. Config: a mod's settings

**Built** (0.2.20, 2026-12-22), as designed but for the "As built" notes. The design: draft 4, the self-review and three review rounds folded in; round 3 found
it ready with its two points added, which are in. A mod says what admins can set; Weld makes the file, checks it,
reloads it, gives every mod commands to see and change its settings, and sends the ones a mod marks to its client
part. Both forms, one source. Builds on 9d-1's commands; nothing here needs 9d-2's `allowed`. Its place in the
outline: `api.md` §6.

Facts about SteelMC are from `steel-work` (upstream `b28464f2a`, woven), `steel-core/src` unless said.

### What exists today

- **Woven mods only: `config.toml` and `weld::config::<T>()`.** The weave copies the mod's `config.toml` beside its
  code and adds a helper (`src/generate.rs:87` `helpers_for`) that calls `__weld_load_config` (`:267`): it reads
  `<WELD_CONFIG_DIR or config/weld>/<id>.toml`, writes the defaults if the file is missing, appends top-level settings
  the file lacks with their comments (`__weld_missing_settings`, tables are skipped), and parses into the mod's serde
  struct. Used by `weld_api`, `hunger_tweak`, `floating_gravel` and `food_extras`.
- **Its gaps**: packages have none (`read_package`, `weld_api/src/package.rs:191`, refuses a `config.toml` in the
  zip); a setting is written down twice (file and struct); **one bad value makes the mod use all its defaults** with
  an error in the log (`generate.rs:293`), so a typo in `weld_api.toml` also turns `missing_mods = "remove"` back into
  `"ask"`; a misspelled name is ignored unless the struct says `deny_unknown_fields`; values are read once
  (`OnceLock`), so a change needs a restart.
- **When it can be read**: registration runs on the main thread (`init_globals`, after SteelMC read its own config;
  the note at `package.rs:66` says before, which is wrong (review 1)), also in SteelMC's own tests and in the world
  tools, which read no SteelMC config. `weld <server> test` sets `WELD_CONFIG_DIR` (`src/main.rs:248`); `weld steel
  check` doesn't (`src/check.rs`), so whatever writes files during registration would drop a `config/weld/` in
  SteelMC's crate folders.
- **SteelMC's `/reload`** (`command/builtins/reload.rs`) spawns `Server::reload_resources` (`server/resources/
  mod.rs:98`, async): prepared on the blocking pool, applied by a server job on the main loop. Its list
  (`RELOADABLE_RESOURCES`, `:36`) is a private static slice with one entry.
- **Commands** run on the main loop, worlds idle, packets closed (`api.md` 9d). `CommandSource` is `Clone`
  (`command/execution/source.rs:249`), so a reply can come later. Weld adds commands in the `arg` hook
  `add_mod_commands` (`weld_api/src/commands.rs:790`), on SteelMC's internal builder.
- **The end of a server tick**: Weld's `head` on `Server::tick_command_data_autosave` (`server/run_loop.rs:391`, hook
  `server_tick`): main loop, every world idle, packets closed.
- **One way into a mod**: `ModRef::enter` (`weld_api/src/hooks.rs:1047`) refuses a call from inside another mod's hook
  (`INSIDE_MOD`), and holds the mod's lock.
- **Client parts** (8f): `weld:mod` carries (mod, channel, bytes) both ways, at most 32,767 bytes a message
  (`weld_api/src/messages.rs`); Weld Client keeps messages that arrive while the parts start (up to 256) and gives
  them to the part's `on-message` (`ClientParts.java`, `received`). The channel names are the mod's own.
- **Libraries**: `toml` 1.2.3 and `serde_json` are in steel-core. `toml_edit` isn't in SteelMC (Weld's own CLI uses
  it).

### Options

**How a mod says its settings**

| | How | For | Against |
|---|---|---|---|
| C1 | Today's: a `config.toml` plus a serde struct, packages too | known; the file is exactly what the admin sees | everything twice; Weld knows neither limits nor allowed values, so no checks, no commands, no "takes effect after a restart" |
| C2 | A derive macro on a struct (doc comments become comments) | one place | a macro crate for both forms, woven into steel-core too; limits need their own attribute language |
| C3 | **One call per setting: `reg.setting("sense_radius", 8)`** and a handle (NeoForge's `ModConfigSpec` builder, one line instead of four **(from knowledge)**) | one place, the same shape as every other `reg.` call; name, type, default, limits and help are data Weld can check, print and send; works through WIT as it is | a setting is a call, not a field |

**Chosen: C3.** The value may be any serde type, so a mod with a big structured setting passes a struct as the default
(C1's strength) without a second mechanism.

**What a bad file does at start**

| | At start | For | Against |
|---|---|---|---|
| B1 | Stop, listing every mistake in every file | nothing runs with settings the admin didn't choose; the same as a bad data file or layout | a typo keeps the server down until it's fixed |
| B2 | That setting's default, and an error in the log | the server comes up | a protection mod silently runs with other limits than its admin wrote |

**Chosen: B1** (question 1). While running, a bad file never changes anything: the old values stay and the admin is
told.

**How a value reaches a package's code**

| | How | Against |
|---|---|---|
| W1 | Every `get` asks the host | a call and a JSON parse per read, in tick hooks |
| W2 | **The host hands a changed value to the guest once; `get` reads the guest's own copy** | two small exports |

**Chosen: W2.** `get` costs the same in both forms.

**Sending settings to the client part**: a new payload and import in `weld:client` (a Weld Client release, a new
bundle format) or **a reserved channel on `weld:mod`** that `weld-client-mod` handles itself. **Chosen: the channel**:
nothing changes in Weld Client or the bundle.

### Chosen design

```rust
pub fn register(reg: &mut Registrar) {
    // config/weld/example_gems.toml, made on the first start: `sense_radius = 8` under its help and limits.
    let radius = reg.setting("sense_radius", 8).range(1, 16).help("How far ruby sense reaches, in blocks.").register();
    let sparkle = reg.setting("polish_sparkle", true).help("A sparkle when a ruby is polished.").synced().register();

    // ...in any hook:  sense(ctx, radius.get())
}
```

**The builder** (`Registrar::setting(name, default) -> SettingBuilder<T>`; the same in `weld-mod`):

| Call | What it does |
|---|---|
| `setting(name, default)` | `T` is the default's type: any `Serialize + DeserializeOwned + Clone + Send + Sync + 'static`. `name` is `a-z 0-9 _`, with dots for tables: `"sense.radius"` is `radius` in `[sense]` |
| `.help(text)` | the comment above it, and what the command shows. Weld adds a line of its own: `# 1 to 16. Default: 8.` |
| `.range(min, max)` | numbers only (a compile error on other types) |
| `.one_of([..])` | texts only; also the command's completions. A serde enum works without it: serde's own message lists the names |
| `.check(\|v\| -> Result<(), String>)` | any other rule for this value, in the mod's words. It can't look at other settings (their new values aren't in yet): values that belong together go in one struct (review 2) |
| `.synced()` | sent to the mod's client part (below). **Players can read it**: said in its doc, off by default |
| `.needs_restart()` | a change waits for the next start |
| `.on_change(\|ev, value\| ..)` | runs after a change is in, with a server event (`world`, `players`, `tell`) |
| `.register()` | the handle, `Setting<T>`, `Copy` |

`Setting<T>`: `get() -> T` (a clone) and `with(|v| ..)` (no clone, for lists). No context needed: a setting is one
value for the server.

**A setting read while registering is a start setting.** `get()` works during `register` (its file is read when the
mod declares its first setting), so a mod can decide what to register: `.food(candy.get(), 0.4)`, a polish time in a
layout, whether a block exists. Such a value is already built in, so a later change can't reach it. Weld sees the read
and treats the setting as `.needs_restart()` by itself: `get()` keeps the start's value, and the change says "from the
next start". "While registering" ends after the late pass, since `blocks().each` runs there, in both forms
(`changes.rs:163`, `call-each`) (review 1). The flag is per thread: SteelMC's tests register in parallel. A read
inside `.check` doesn't count, nor do Weld's own reads of `weld_api`'s settings (review 2: a package using
`blocks().each` would otherwise freeze the time limits). `reg.setting` inside `each` is a registration error.
`.needs_restart()` is for a setting read once *after* that, which Weld can't tell from a normal read: in
`on_server_started`, or in a woven `block_behavior` closure (run in `init_behaviors`).

**The value's path.** TOML from the file becomes JSON (`serde_json::Value`), checked against the limits by the host,
then turned into `T` by the mod's own serde, natively and in the guest: one path for both forms, as saved data's. A
default goes through JSON *text* (`to_string`), not `to_value`: that way `0.4_f32` is written as `0.4`, not
`0.4000000059604645`. Numbers are compared by value (`8` is `8.0` for a float setting). TOML's `inf` and `nan`, which
JSON lacks, are refused by name; so are its dates.

**A struct as a setting survives a mod's update (reviews 1, 2).** The file's value is tried as it is. If serde refuses
it, Weld fills in the keys it lacks from the default and tries again, then takes out every filled key the value also
reads without, so only fields that are really needed are filled, and a key an admin took out of a map stays out. Still
refused: the first error is the one shown. A new field that serde can fill itself (an `Option`, `#[serde(default)]`)
gets serde's value, as anywhere in Rust; structs inside lists aren't filled in. An empty `Option` field is left out of
the file. The value that was read is turned back into JSON: a key of the file that isn't in it is misspelled or gone,
and gets the unknown-key warning. (serde's `alias` and `skip_serializing_if` can cause a false warning, and an `alias`
beside a filled-in key an error: documented.)

Refused when registering: a default TOML can't hold (`None` as the whole value or in a list; NaN; a non-text map key,
an integer over `i64::MAX`), a name over 64 characters, a default outside its own limits, two settings of one name, a
name that is also another's table.

**The file.**

- `config/weld/<id>.toml`, where today's are. Written and changed with **`toml_edit`** (new in steel-core; the `toml`
  crate's sibling, from the same project, and Weld's CLI has it): the admin's comments, order and other keys stay.
- Registration only **reads**; a missing file means defaults, in memory. **Files are written from `weld_api`'s
  `init()`** (in `SteelServer::start`), so tests, `weld steel check` and the world tools never make one: a new file,
  or the settings an existing one lacks, each under its comment, in its table (tables included, unlike today). Written
  to a temporary file and renamed. A failed write is a warning: the values are already right.
- A key no setting has: a warning at start and in every reload, with the nearest name ("`sense_radus` isn't a setting
  of example_gems; did you mean `sense_radius`?"). It stays in the file.
- At most 1 MiB. A byte order mark (Notepad's) is skipped. `toml_edit` drops Windows line ends (`raw_string.rs:97`),
  so Weld notes them when reading and puts them back when writing (review 1).
- `init()` reads the file again before it adds settings: the start may have waited on a console question while the
  admin edited it. If it's no longer valid then, nothing is written, with a warning; the values in use stay.
- **SteelMC's own tests** use defaults unless `WELD_CONFIG_DIR` is set: `steel-work/steel-core/config/weld/` holds old
  files that would stop them (review 1).
- **The world tools read the files, and stop on a bad one as the server does** (`check`, `content`) (review 2): a
  start setting may decide which blocks exist, so with defaults `check` could call good chunks broken. `forget` needs
  only the installed ids: it warns and goes on. `discard-chunk` registers nothing.

**Changing settings while the server runs.** Weld's own command, for every mod, so no mod writes a `/<mod> reload`:

| Command | Does |
|---|---|
| `/weld config` | the mods that have settings |
| `/weld config <mod>` | its settings, values, and which wait for a restart |
| `/weld config <mod> <setting>` | value, default, limits, help |
| `/weld config <mod> <setting> set <value>` | checks it, changes it in the file, and applies it |
| `/weld config <mod> <setting> reset` | the same, with the default |

- Ops only (`weld_api.command.weld`).
- **Edited the file by hand? `/reload`**, vanilla's own command, reads every mod's file again; there's no second
  command for it (review 2). A `head` hook on its executor `start_reload` (`command/builtins/reload.rs`) starts the
  settings job and tells whoever asked, in a message of its own: `/reload` itself doesn't wait for it (review 1: not
  on `reload_resources`, which doesn't know who that is).
- Built on SteelMC's internal builder in the existing `add_mod_commands` hook, **not** as a mod's command: a mod
  command runs inside `ModRef::enter`, from which no other mod can be called. The tree is a literal per mod with one
  argument for the setting (fixed suggestions, so the console completes them too) and `rest()` for the value: about
  four nodes a mod, not one per setting. The value's completions (`.one_of`, `true`/`false`) come from a closure that
  looks up the setting typed before it; the console, which gets only fixed suggestions, has none (review 1).
- `<value>` is read as TOML (`8`, `["a", "b"]`). For a setting whose default is text, the whole rest is the text
  unless it's quoted, so `set name true` and `set install_message Hello there` do what they look like (review 1).
- Left out where mod commands are: the recovery rebuild without mods, and SteelMC's own tests. A mod command named
  `weld` gets the clash warning.
- **One queue of jobs, owned by the main loop (review 2).** A `set`, a `reset` and a `/reload` are each a job; one is
  active from reading its file until its values are in, the next starts after it, so a reload can't put back a value
  that a `set` just changed. The active job's file work is on the blocking pool; its new values go in on the main loop
  at the end of a tick (Weld's `server_tick` spot, before the `on_server_tick` handlers, and before its early return
  for servers without events). So a value never changes in the middle of a tick. No lock is held from one part to the
  next: a stopping server never waits for a tick that won't come.
- `set` and `reset` are SteelMC's **suspended commands** (`executes_suspended`, `CommandSuspensionOrder::Global`, as
  `/reload`): the command only waits for its job's outcome and replies from its `poll`, so `/execute store success`
  and a function's next line see the real result. If the admin leaves meanwhile, SteelMC cancels the waiting, never
  the job.
- `set` in order: the host's and the mod's checks (in the executor: main loop, worlds idle), then the file (read
  fresh, one key changed, written), then the new value at the end of a tick. If the server stops between the last two,
  the next start has the new value (only the reply is lost). If the mod fails or is switched off between them: "saved,
  but not applied". A refused value or a failed write changes nothing. If the file isn't valid TOML it refuses and
  says where (self-review). It applies **only its own setting**: other edits in the file wait for `/reload` (review
  3).

**Applying a mod's new values** (main loop, per mod):

```text
apply(mod, file):
    changed = settings whose value in the file differs from the one in use
    errors  = host checks (type of number, range, one_of) ++ mod's checks (T's serde, .check) on all of `changed`
    if any error: report every one with its line; nothing of this mod changes; return
    for s in changed: if s needs a restart: remember "waits for a restart"; else: s.value = new
    // a package gets both kinds in one `apply-settings`, each marked
    send the synced ones to players                           // not those that wait
    for s in changed, not waiting: s.on_change(ev, value)     // all values are already in
```

- **A missing file or key while running (review 1).** A missing file is an error and the old values stay (an editor
  may be saving it). A missing key means its default, and the reply names it. `/weld config <mod> <setting> reset`
  writes the default out, and makes the file if it's gone.
- **All or nothing per mod**, so two settings that belong together never split; one mod's mistake doesn't stop
  another's reload.
- **"Differs" (review 3):** Weld keeps two JSON texts per setting, the file's as last accepted and the value as the
  mod read it. The same file text is unchanged at once; another is checked, and unchanged after all if the mod reads
  the same value from it (an old file whose struct got a field filled in, `8` and `8.0`). It's against the value in
  use, or for a start setting the start's: setting it back clears "waits for a restart" (self-review).
- Natively a handle points to a leaked slot with an `RwLock<Arc<T>>`, one per registration (tests register many
  times); `with` clones the `Arc` and lets go of the lock first, so its closure may take its time. A package's checks
  and its new values are one call (`apply-settings`).
- **Timed per call** (`Timing::PerCall`, as a command's executor), for checks, new values and `on_change` alike: only
  `tick_limit_ms` (1 second) is a failure (review 1). Counted per tick, an admin's `set` on a busy server could push a
  mod over its budget and, with `on_mod_failure = "stop"`, stop the server. `on_change` needs a path of its own for
  this, like `enter_command` (server events use the per-tick one); too many world changes there are dropped with an
  error in the log, and the mod stays on (review 3).
- A mod that is switched off: its file can be changed, its values aren't (the reply says so).

**Synced settings.** At join (at the top of `player_joined_event`, beside the HUD's, so before the mod's own join
hook) and after a change, the server sends the mod's synced values (after a change, the changed ones) to players whose
game runs its client part, on the reserved channel `weld:settings`: repeated (name, JSON text), both with a VarInt
length. `weld-client-mod` keeps the texts and parses one only when asked:

```rust
c.on_setting("polish_sparkle", |ctx, on: bool| ..);        // when it arrives, and on every change
if ctx.setting::<bool>("polish_sparkle").unwrap_or(true) { .. }
```

- Channels starting with `weld:` become reserved: `on_client_message`, `send_to_client` and the client's `on_message`
  refuse them (Weld's own message goes under that check). No package uses one.
- A client part that has fallen 256 messages behind loses messages (`PartRunner.java`), a changed setting too; it gets
  them again at the next join. Documented, not worked around.
- A setting's text over 30,000 bytes is refused like any bad value; several are packed into as few messages as fit.
- No client part, no message. A client part that never asks costs nothing: the JSON parser is only linked in when
  `setting` is used.

**`weld_api`'s own settings move to this**, so a typo stops being "all defaults", and the install message, time limits
and `on_mod_failure` can be changed live. `missing_mods` and `remove_mod_data` are only used at start
(`needs_restart`). The names and the file stay the same. `companion::settings()`, read on almost every hook call,
becomes one ready `Arc<Settings>`, swapped when they change, its callers in `insert/steel_login.rs` with it.
`weld_api` has no `register` of its own, and its limits are needed while packages register (`run_each`), so **its
settings are declared and read as the first thing `register_all` does**; where no registry was built, the defaults
count (review 1).

**`weld::config::<T>()` stays for woven mods that don't use the API** (Pumpkin has no `weld_api`). The rule is one of
the two per mod: the weave refuses a `config.toml` in a `mode = "api"` mod, and passes the ids of the other mods that
have one, so `reg.setting` in one of those is a registration error. The three SteelMC examples that patch code
(`hunger_tweak`, ...) keep it, as the example of it.

**WIT** (`weld:api@0.1.17`; a server at 0.1.16 refuses the package by name, as always):

```wit
resource setting-builder {
    constructor(name: string, default: string);          // the default as JSON
    help: func(text: string);
    int-range: func(min: s64, max: s64);
    float-range: func(min: f64, max: f64);
    one-of: func(values: list<string>);
    synced: func();
    needs-restart: func();
    on-change: func(hook: u32);
    register: func() -> tuple<u32, string>;              // its number, and its value now (JSON)
}
setting-checked: func(setting: u32, value: result<string, string>); // while registering: as the mod read it, or why not
setting-read: func(setting: u32);                        // read while registering: a start setting
// exports
apply-settings: func(values: list<tuple<u32, string, bool>>) -> list<result<string, string>>;
    // checks all; if none is refused, takes over those marked `true` (a check before writing, and a setting that waits
    // for a restart, are `false`)
call-setting-changed: func(hook: u32, ev: borrow<server-event>);
```

`declare`-like calls that answer while registering are new for packages (today `register` only records), but `owner()`
already answers there, and reading a file needs no registry. A bad value goes on the start's list of errors, not
through `misuse`, which would report only the first and drop the package's other calls (review 1): `register` gives
the default back and the package registers on. The settings and their errors are handed back also when `register`
traps, and `run_each` collects the reads and the "declared inside `each`" error as well (review 3). The exports are
looked up only for a mod that declared settings, so older packages are untouched.

**Weld Client**: no change; bundle format 8 stays. `weld-client-mod` gains `setting` and `on_setting` (and `serde`,
`serde_json`), with the same `weld:client@0.1.0`.

**Example Gems**: `sense_radius` (1 to 16), `vein_size` (0 to 64), `polish_ticks` (read by the layout while
registering: a start setting), `polish_sparkle` (synced).

### Execution context, failures

| Where | Thread, locks | A failure |
|---|---|---|
| Declaring and the first read | main, registration | a registration error with the file, line and setting, listed with all others; the start stops. No world is open |
| Writing new files (`init`) | main, before the server runs | a warning; the server runs with the right values |
| Reading files for a reload, writing for a `set` | the blocking pool, no lock (one job at a time) | a red reply; nothing changes |
| Checks and new values | main loop, worlds idle, packets closed; the mod's lock, one mod at a time | a bad value: a reply. A trap in `.check` (or a native panic outside release; in release it aborts, as every woven hook): the mod failed (`on_mod_failure`), its values unchanged |
| `on_change` | the same; its world changes queued as a server event's | over 1 second, a trap: as any hook; the new values stay |
| `get`, `with` | any thread; a read lock while the `Arc` is cloned | none |

### Data lifecycle

| Change | What happens |
|---|---|
| A mod adds a setting | the next start adds it to the file, at its default, with its comment |
| A mod renames one | a new setting at its default; the old key stays in the file with the unknown-key warning. Moving the value (`renamed_from`) can be added when a mod needs it |
| A mod drops one | the key stays, with the unknown-key warning |
| A mod changes a type or narrows a range | a value that no longer fits stops the start, naming the line, the limits, and a line to put there instead |
| A mod adds a field to a struct setting | its default is used; the file is left as it is |
| A mod changes a default | files that have the old value keep it (as every loader does); `/weld config` shows both |
| A mod is removed, or added again | its file stays and is found again |
| Woven becomes a package, or back | the same file, the same values |

### Performance budget

- `get`: under 50 ns for a number, natively (a read lock and a clone), and less in a package (its own memory). A bench
  reads one in a loop.
- Start: under 1 ms per mod with a file. No settings, no file, no cost.
- A reload of 100 files: off the main loop; applying under 1 ms per mod that changed.

### Bugs we could cause, and the tests

| # | Bug | Consequence | Test | Step |
|---|---|---|---|---|
| E1 | A bad value turns into all defaults (today's) | a server runs with settings nobody chose | unit: one bad value: the start stops, naming it and every other mistake | 9e-1 |
| E2 | Writing the file loses an admin's comments, order, keys or line ends | angry admins | unit: a file with comments, tables, an unknown key, and Windows line ends, after adding and after a `set`: only the new lines differ | 9e-1, 9e-2 |
| E3 | A new top-level setting lands inside the last `[table]` | read as another setting | unit: add to a file that ends in a table, read it back | 9e-1 |
| E4 | Tests or the world tools write `config/weld/` | junk in SteelMC's folders | unit: registering writes nothing; `init` does | 9e-1 |
| E5 | The forms read a value differently (`f32`, a big integer, an enum) | a mod behaves differently as a package | unit: Example Gems' and `hello_wasm`'s settings from one file, both forms; `8` for a float, `inf`, a struct with a field missing | 9e-1 |
| E6 | A setting used while registering seems to change live | the item keeps the old value while `get` says otherwise | unit: read in `register` and in `blocks().each`, both forms: marked (9e-1); change it with a live one, reload: only the live one changes, the other says "from the next start" | 9e-1, 9e-2 |
| E7 | Half a mod's changes apply | two settings that belong together disagree | unit: one good, one bad: neither changes, both forms | 9e-2 |
| E8 | A value changes during a world tick | different values within one tick | unit: a `set` is applied only at the tick's end | 9e-2 |
| E9 | The command calls a mod from inside a mod's hook | the change is silently skipped | unit: `set` on a package's setting: its `get` in a hook gives the new value; the same with another mod's `on_change` set | 9e-2 |
| E10 | Two changes at once overwrite each other's file | a lost setting | unit: two `set`s and a reload in one tick: file and memory agree; the admin leaves, or the server stops, between writing and applying | 9e-2 |
| E11 | A reload reads a half-saved file | settings reset | unit: cut the file off, delete it, take one key out: old values stay twice, the third gives that default and says so | 9e-2 |
| E12 | A setting that isn't synced reaches players | a secret leaks | unit: the message holds only synced ones | 9e-4 |
| E13 | A mod's own channel clashes with the reserved one | a mod's message is read as settings | unit: `weld:` channels refused on both sides | 9e-4 |
| E14 | The join's values arrive before the part is ready, or after the mod's own join message | the part shows the default | unit: sent before the join hooks; in game: `polish_sparkle = false`, join, polish: no sparkle | 9e-4 |
| E16 | `weld_api`'s own settings change meaning | the companion rule or time limits differ after the update | unit: today's `weld_api.toml` gives the same settings, already while packages register; they still change live with a package that uses `blocks().each` | 9e-3 |
| E17 | A slow check or `on_change` counts as the mod being stuck | the server stops over an admin's `set` | unit: 100 ms of `on_change` on a mod already over its tick budget: a warning | 9e-2 |
| E18 | A mod's update adds a field to a struct setting | the server doesn't start, for nothing the admin did | unit: an old file with a new struct; a misspelled field gets the warning; reloading that old file changes nothing and calls no `on_change`; a map key taken out stays out | 9e-1 |
| E19 | One package's bad value hides the others | fix, restart, next mistake | unit: two in one package, one in a woven mod: all three listed | 9e-1 |
| E20 | `/weld` breaks SteelMC's command tests or the build without mods | `weld steel check` fails, no recovery | unit: absent in both; a mod's own `weld` command gets the warning | 9e-2 |
| E21 | The file can't be written (read-only), or the mod is switched off | the reply says it worked | unit: a red reply and the old value; "saved, but the mod is off" | 9e-2 |
| E22 | A world tool runs on defaults after a typo | `check` calls good chunks broken, and an admin deletes them | unit: `check` with a bad file stops | 9e-1 |

### Build order

1. **9e-1: declaring and reading**, both forms (WIT 0.1.17): the builder, checks, the file (made, completed), start
   errors. WIT 0.1.17 is whole from here, but what later steps bring (`on-change`, `synced`, `apply-settings`) is only
   noted; it isn't released before 9e-4. *In game*: Example Gems' `sense_radius = 3`, a restart, K senses only 3
   blocks; a typo stops the start with its line.
2. **9e-2: changing while running**: the job queue, `/weld config`, `/reload`, `on_change`, start settings. *In game*:
   `/weld config example_gems sense_radius set 12`, K at once; `polish_ticks` says "from the next start".
3. **9e-3: `weld_api`'s own settings** (review 2: it touches every hook's limits and the login code, so on its own).
   *In game*: change `install_message` live, join without Weld Client.
4. **9e-4: synced settings**: the channel, `weld-client-mod`. *In game*: turn `polish_sparkle` off and on while a
   friend polishes. Then the release.

### As built: 9e-1, declaring and reading

- The value side (`Setting<T>`, reading JSON as `T`, filling in a struct's new fields, `.range`'s number types) is one
  file, `weld_api/src/setting.rs`, compiled into both forms. The server's side is `settings_file.rs`.
- The comment also says "A change needs a restart." for `.needs_restart()` and start settings. A struct or map default
  gets a `[table]` of its own.
- Before a file is written, the new text is read back and compared: every value the admin had must be the same, or
  nothing is written. New settings in an inline or dotted table get no comment (there's no line for one).
- A mod's text setting takes a `String` (`"ask".to_owned()`): a `&str` can't be read from a file.
- **A mistake now reaches the log.** A release build's panic ended the process before SteelMC's log task wrote the
  message, so any registration mistake could stop the start without a reason. `register_all` logs the list and waits
  half a second first.
- The guest's `apply-settings` and `call-setting-changed` are in, but the server doesn't call them before 9e-2.
- Example Gems: `polish_sparkle` comes with 9e-4, which it's the test of.

### As built: 9e-2, changing while running

- `settings_live.rs` has the job queue and applies new values; `settings_command.rs` has `/weld config`. Both work on a
  `Live`; the server has one, a test its own, and SteelMC's own tests none (so no `/weld` there).
- Checks, new values and `on_change` all go in through `ModRef::enter_command`, 9d's way in for commands: it's timed per
  call and hands too many changes back instead of failing the mod. No new path was needed.
- `/weld` is registered before the mods' commands, so a mod's own `weld` gives way (`/<mod>:weld`), with the usual
  warning. Without settings on the server there is no `/weld`.
- A file that's gone is made again by `set` too, not only by `reset`, with the values the server has.
- A struct is changed field by field, so the comments inside its table stay. The new text is read back and compared, as
  when settings are added.
- A `/reload` shows its mistakes and unknown keys in chat as well as in the log.

### As built: 9e-3, `weld_api`'s own settings

- `companion::declare` runs first in `register_all`; `weld_api`'s `config.toml` is gone. `companion::settings()` gives
  an `Arc<Settings>`; after a change all nine are swapped at once.
- Weld's own settings don't go through `ModRef`: they can't be "switched off", and a `tick_limit_ms` that's too low can
  always be raised again.
- New limits, so a typo can't stop the server: `tick_limit_ms` 50 to 600,000, `tick_budget_ms` 1 to 60,000,
  `over_budget_ticks` 1 to 1,000,000. A file with a value outside them stops the start with its line, where it was taken
  before.
- `/weld` is now on every server with mods, since `weld_api` always has settings.

### As built: 9e-4, synced settings

- `messages.rs` packs and sends them (`send_settings`), `settings_live.rs` says when: `joined`, and after a change
  before the `on_change` hooks. `weld-client-mod` keeps every value of a message before it runs a handler, so a handler
  sees all the new ones.
- A mod's `on_client_message` on a `weld:` channel is a registration error; `send_to_client` drops one with a debug
  line, as any bad channel; the client part's `on_message` says so in the game's log.
- The 30,000 byte limit is checked with the other limits, so it's a mistake with its line at the start.
- `setting::<T>()` that doesn't fit the value gives `None` and a line in the game's log.

### Changes to other documents when built

`api.md` §6's 9e row links here; its decision log gets C3, B1, W2 and the reserved channel; the comment at
`package.rs:66` is corrected.

### Open questions

1. **A mistake in a settings file at start: stop, or go on with defaults?** Say an admin writes `sense_radius =
   "big"`. Stopping means they see it right away, in a list with the line; going on means the server is up, with a
   value they didn't choose and an error in a long log. Recommended: **stop**.
2. **`/weld` as the command's name** for every mod's settings, ops only. Recommended: **yes**; a mod can still make
   its own `/<mod>` command that uses `on_change` and `get`.
3. **Settings per world?** Now a setting is one value for the whole server. A mod that wants one per dimension uses a
   map (`{"minecraft:the_nether" = 4}`) as one setting. Recommended: **no per-world files**.
4. **Players' own settings** (a player turns the sparkle off for themself, in a screen in Weld Client): not in 9e; a
   mod can do it with `player_data` and a command. Recommended: **later**, with the Weld app's settings screens, since
   both can be drawn from the same list 9e makes.
