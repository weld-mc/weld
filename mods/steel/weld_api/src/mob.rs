//! The words a mod uses for mobs (step9i.md): the same file for woven mods and packages (`weld-mod` includes it).

/// A mob a mod registered (`reg.mob("ruby_golem")`): wherever a kind of entity is asked for, this or a name such as
/// `"minecraft:pig"` fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModMob(pub(crate) &'static str);

impl ModMob {
    /// Its full name, "example_gems:ruby_golem".
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.0
    }
}

impl AsRef<str> for ModMob {
    fn as_ref(&self) -> &str {
        self.0
    }
}

/// What kind of mob it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MobKind {
    /// As cows and golems: it stays when players go away, and is there in Peaceful.
    #[default]
    Creature,
    /// As zombies: it's gone in Peaceful and far from players, likes the dark, can't be led, and is under "Hostile
    /// Creatures" in the sound settings.
    Monster,
}

/// What a mob does by itself, by priority: the first that wants to and can goes before the ones after it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Goal {
    Float,
    Melee(f64),
    Leap(f32),
    Panic(f64),
    Stroll(f64),
    LookAtPlayers(f32),
    LookAround,
    /// What the mod's code says (`walk_to`, `look_at`).
    Orders,
}

#[allow(dead_code, reason = "each form uses one direction of `sent` and `read`")]
impl Goal {
    /// How a package sends it: its name and its number. Not a list of cases, so that a new goal leaves older mods as they are.
    pub(crate) fn sent(self) -> (&'static str, f64) {
        match self {
            Self::Float => ("float", 0.0),
            Self::Melee(n) => ("melee", n),
            Self::Leap(n) => ("leap", f64::from(n)),
            Self::Panic(n) => ("panic", n),
            Self::Stroll(n) => ("stroll", n),
            Self::LookAtPlayers(n) => ("look_at_players", f64::from(n)),
            Self::LookAround => ("look_around", 0.0),
            Self::Orders => ("orders", 0.0),
        }
    }
    #[expect(clippy::cast_possible_truncation, reason = "it was one before it was sent")]
    pub(crate) fn read(name: &str, n: f64) -> Option<Self> {
        Some(match name {
            "float" => Self::Float,
            "melee" => Self::Melee(n),
            "leap" => Self::Leap(n as f32),
            "panic" => Self::Panic(n),
            "stroll" => Self::Stroll(n),
            "look_at_players" => Self::LookAtPlayers(n as f32),
            "look_around" => Self::LookAround,
            "orders" => Self::Orders,
            _ => return None,
        })
    }
}

/// What a mob does by itself (`.goals(|g| g.float().melee(1.0).stroll(0.6))`): the first in the list goes first. Speeds are
/// times its own (`.speed`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Goals(pub(crate) Vec<Goal>);

impl Goals {
    fn with(mut self, goal: Goal) -> Self {
        self.0.push(goal);
        self
    }
    /// Swims up when it's in water, so it doesn't drown.
    #[must_use]
    pub fn float(self) -> Self {
        self.with(Goal::Float)
    }
    /// Goes to its target (`.targets`) and hits it, as hard as `.attack` says.
    #[must_use]
    pub fn melee(self, speed: f64) -> Self {
        self.with(Goal::Melee(speed))
    }
    /// Jumps at its target when it's near, as spiders do; 0.4 is a spider's jump. Goes before `melee`.
    #[must_use]
    pub fn leap(self, height: f32) -> Self {
        self.with(Goal::Leap(height))
    }
    /// Runs about when it's hurt or burns.
    #[must_use]
    pub fn panic(self, speed: f64) -> Self {
        self.with(Goal::Panic(speed))
    }
    /// Walks somewhere now and then, not into water.
    #[must_use]
    pub fn stroll(self, speed: f64) -> Self {
        self.with(Goal::Stroll(speed))
    }
    /// Looks at a player that's this near, in blocks, now and then.
    #[must_use]
    pub fn look_at_players(self, distance: f32) -> Self {
        self.with(Goal::LookAtPlayers(distance))
    }
    /// Looks here and there.
    #[must_use]
    pub fn look_around(self) -> Self {
        self.with(Goal::LookAround)
    }
    /// Goes and looks where the mod's code says (`ctx.me().walk_to(pos, 1.0)`, `look_at`). What's before it in the list goes first,
    /// what's after it waits: after `melee`, it fights before it obeys.
    #[must_use]
    pub fn orders(self) -> Self {
        self.with(Goal::Orders)
    }
}

/// How a mob's `walk_to` goes (`ctx.me().order()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// It hasn't begun, or something before it in its goals is busy.
    Waiting,
    Walking,
    /// It's there: beside it, for a wide mob.
    Arrived,
    /// It came as near as it could.
    NoWay,
    /// It walked for half a minute without getting there.
    TookTooLong,
}

/// Whom a mob goes for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Target {
    WhoHurtMe { call: bool },
    Nearest(String),
}

#[allow(dead_code, reason = "each form uses one direction of `sent` and `read`")]
impl Target {
    /// How a package sends it: its name and whom.
    pub(crate) fn sent(self) -> (&'static str, String) {
        match self {
            Self::WhoHurtMe { call: false } => ("who_hurt_me", String::new()),
            Self::WhoHurtMe { call: true } => ("who_hurt_me_or_mine", String::new()),
            Self::Nearest(kind) => ("nearest", kind),
        }
    }
    pub(crate) fn read(name: &str, whom: String) -> Option<Self> {
        Some(match name {
            "who_hurt_me" => Self::WhoHurtMe { call: false },
            "who_hurt_me_or_mine" => Self::WhoHurtMe { call: true },
            "nearest" => Self::Nearest(whom),
            _ => return None,
        })
    }
}

/// Whom a mob goes for (`.targets(|t| t.who_hurt_me().nearest("minecraft:player"))`): the first in the list goes first.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Targets(pub(crate) Vec<Target>);

impl Targets {
    fn with(mut self, target: Target) -> Self {
        self.0.push(target);
        self
    }
    /// Whoever hurt it.
    #[must_use]
    pub fn who_hurt_me(self) -> Self {
        self.with(Target::WhoHurtMe { call: false })
    }
    /// Whoever hurt it, and the others of its kind near it join in, as wolves and zombified piglins do.
    #[must_use]
    pub fn who_hurt_me_or_mine(self) -> Self {
        self.with(Target::WhoHurtMe { call: true })
    }
    /// The nearest of a kind it can see within its `.follow_range`: `"minecraft:player"`, another mob's name, or a tag with a
    /// `#` in front, `"#minecraft:undead"`. Never a player in Creative.
    #[must_use]
    pub fn nearest(self, kind: impl AsRef<str>) -> Self {
        self.with(Target::Nearest(kind.as_ref().to_owned()))
    }
}

/// A mob's sounds (`.sounds(..)`): `MobSounds::of("minecraft:iron_golem").hurt(clang)`. What's left out is the game's sound for
/// any mob; steps are the ground's, and without `ambient` it's quiet.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MobSounds {
    pub(crate) like: Option<String>,
    pub(crate) hurt: Option<String>,
    pub(crate) death: Option<String>,
    pub(crate) step: Option<String>,
    pub(crate) ambient: Option<String>,
}

impl MobSounds {
    /// The game's for any mob, to change some.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    /// Those of one of the game's mobs, "minecraft:iron_golem" (as far as it has them).
    #[must_use]
    pub fn of(mob: &str) -> Self {
        Self { like: Some(mob.to_owned()), ..Self::default() }
    }
    /// When it's hurt.
    #[must_use]
    pub fn hurt(mut self, sound: impl AsRef<str>) -> Self {
        self.hurt = Some(sound.as_ref().to_owned());
        self
    }
    /// When it dies.
    #[must_use]
    pub fn death(mut self, sound: impl AsRef<str>) -> Self {
        self.death = Some(sound.as_ref().to_owned());
        self
    }
    /// Each step.
    #[must_use]
    pub fn step(mut self, sound: impl AsRef<str>) -> Self {
        self.step = Some(sound.as_ref().to_owned());
        self
    }
    /// Now and then, by itself.
    #[must_use]
    pub fn ambient(mut self, sound: impl AsRef<str>) -> Self {
        self.ambient = Some(sound.as_ref().to_owned());
        self
    }
}

/// A mob being made, as both forms' builders collect it (its drops are the builder's own).
#[derive(Debug, Clone, PartialEq)]
pub struct MobSpec {
    pub(crate) kind: MobKind,
    pub(crate) size: (f32, f32),
    pub(crate) eyes: Option<f32>,
    pub(crate) attributes: Vec<(String, f64)>,
    pub(crate) xp: u32,
    pub(crate) fire_immune: bool,
    pub(crate) despawns: Option<bool>,
    pub(crate) sounds: MobSounds,
    pub(crate) goals: Vec<Goal>,
    pub(crate) targets: Vec<Target>,
    pub(crate) egg: bool,
    pub(crate) name: Option<String>,
}

impl Default for MobSpec {
    fn default() -> Self {
        Self {
            kind: MobKind::Creature,
            size: (0.6, 1.8),
            eyes: None,
            attributes: Vec::new(),
            xp: 0,
            fire_immune: false,
            despawns: None,
            sounds: MobSounds::default(),
            goals: Vec::new(),
            targets: Vec::new(),
            egg: false,
            name: None,
        }
    }
}

/// The mob builder's words, for a `self.spec`.
macro_rules! mob_words {
    () => {
        /// What kind it is: a creature until said otherwise.
        pub const fn kind(mut self, kind: MobKind) -> Self {
            self.spec.kind = kind;
            self
        }
        /// How wide and high it is, in blocks: 0.6 and 1.8 (a player's) until set.
        pub const fn size(mut self, width: f32, height: f32) -> Self {
            self.spec.size = (width, height);
            self
        }
        /// How high its eyes are, in blocks. Without it: 0.85 of its height.
        pub const fn eyes(mut self, height: f32) -> Self {
            self.spec.eyes = Some(height);
            self
        }
        /// How much health it has: two for each heart, 20 until set.
        pub fn health(self, most: f64) -> Self {
            self.attribute("minecraft:max_health", most)
        }
        /// How fast it is: a cow is 0.2, a zombie 0.23, a wolf 0.3. 0.25 until set.
        pub fn speed(self, speed: f64) -> Self {
            self.attribute("minecraft:movement_speed", speed)
        }
        /// How much health a hit of its takes (`melee` in its goals).
        pub fn attack(self, damage: f64) -> Self {
            self.attribute("minecraft:attack_damage", damage)
        }
        /// Its armor: a full iron one is 15.
        pub fn armor(self, armor: f64) -> Self {
            self.attribute("minecraft:armor", armor)
        }
        /// How far it sees a target and finds its way, in blocks: 16 until set.
        pub fn follow_range(self, blocks: f64) -> Self {
            self.attribute("minecraft:follow_range", blocks)
        }
        /// What it starts with of any attribute, the game's or a mod's:
        /// `.attribute("minecraft:knockback_resistance", 0.8)`. The last one of a name counts.
        pub fn attribute(mut self, attribute: impl AsRef<str>, value: f64) -> Self {
            self.spec.attributes.push((attribute.as_ref().to_owned(), value));
            self
        }
        /// The experience a player gets for it: a cow gives 1 to 3, a zombie 5. None until set.
        pub const fn xp(mut self, points: u32) -> Self {
            self.spec.xp = points;
            self
        }
        /// Fire and lava don't hurt it.
        pub const fn fire_immune(mut self) -> Self {
            self.spec.fire_immune = true;
            self
        }
        /// Whether it goes away far from players. Without it: monsters do, creatures don't.
        pub const fn despawns(mut self, does: bool) -> Self {
            self.spec.despawns = Some(does);
            self
        }
        /// Its sounds.
        pub fn sounds(mut self, sounds: MobSounds) -> Self {
            self.spec.sounds = sounds;
            self
        }
        /// What it does by itself, the most important first: `.goals(|g| g.float().melee(1.0).stroll(0.6).look_around())`.
        /// Without goals it stands still.
        pub fn goals(mut self, goals: impl FnOnce(Goals) -> Goals) -> Self {
            self.spec.goals = goals(Goals::default()).0;
            self
        }
        /// Whom it goes for, the most important first: `.targets(|t| t.who_hurt_me().nearest("minecraft:player"))`. It needs
        /// `melee` in its goals to do something about it.
        pub fn targets(mut self, targets: impl FnOnce(Targets) -> Targets) -> Self {
            self.spec.targets = targets(Targets::default()).0;
            self
        }
        /// Adds its spawn egg, the item `<mod id>:<name>_spawn_egg`, in the mod's creative tab. Its picture is the mod's
        /// `textures/item/<name>_spawn_egg.png`; without one it looks like the egg of the mob whose sounds it has, or a pig's.
        pub const fn spawn_egg(mut self) -> Self {
            self.spec.egg = true;
            self
        }
        /// What players read. Without it: its name in title case. An `entity.<mod>.<name>` in the mod's language files wins.
        pub fn name(mut self, text: &str) -> Self {
            self.spec.name = Some(text.to_owned());
            self
        }
    };
}
pub(crate) use mob_words;
