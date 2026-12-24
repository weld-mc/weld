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
    /// As cows: a creature that has young, follows its `.food(..)` and is bred with it. `reg.animal(..)` starts with this.
    Animal,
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
    Breed(f64),
    FollowFood(f64),
    FollowParent(f64),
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
            Self::Breed(n) => ("breed", n),
            Self::FollowFood(n) => ("follow_food", n),
            Self::FollowParent(n) => ("follow_parent", n),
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
            "breed" => Self::Breed(n),
            "follow_food" => Self::FollowFood(n),
            "follow_parent" => Self::FollowParent(n),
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
    /// Goes to another of its kind when both were fed, and they have a young one. For animals.
    #[must_use]
    pub fn breed(self, speed: f64) -> Self {
        self.with(Goal::Breed(speed))
    }
    /// Follows a player who holds its `.food(..)`. For animals.
    #[must_use]
    pub fn follow_food(self, speed: f64) -> Self {
        self.with(Goal::FollowFood(speed))
    }
    /// Stays near a grown-up while it's young. For animals.
    #[must_use]
    pub fn follow_parent(self, speed: f64) -> Self {
        self.with(Goal::FollowParent(speed))
    }
    /// All that a cow does, in a cow's order: float, panic, breed, follow food and its parent, stroll, look at players and around.
    #[must_use]
    pub fn like_a_cow(self) -> Self {
        self.float().panic(2.0).breed(1.0).follow_food(1.25).follow_parent(1.25).stroll(1.0).look_at_players(6.0).look_around()
    }
    /// Goes and looks where the mod's code says (`ctx.me().walk_to(pos, 1.0)`, `look_at`). What's before it in the list goes first,
    /// what's after it waits: after `melee`, it fights before it obeys.
    #[must_use]
    pub fn orders(self) -> Self {
        self.with(Goal::Orders)
    }
}

/// Where and how many of a mob appear by themselves: `.spawn(Spawn::in_biomes("#minecraft:is_forest").up_to(2))`. Not with the
/// game rule `spawn_mobs` off.
#[derive(Debug, Clone, PartialEq)]
pub struct Spawn {
    pub(crate) biomes: Vec<String>,
    pub(crate) up_to: Option<u32>,
    pub(crate) every: Option<u32>,
    pub(crate) group: (u32, u32),
    pub(crate) new_chunks: Option<f64>,
}

impl Spawn {
    /// In a biome or a `#tag` of them: "minecraft:desert", "#minecraft:is_overworld".
    #[must_use]
    pub fn in_biomes(biomes: &str) -> Self {
        Self { biomes: vec![biomes.to_owned()], up_to: None, every: None, group: (1, 1), new_chunks: None }
    }
    /// In these too.
    #[must_use]
    pub fn and_in(mut self, biomes: &str) -> Self {
        self.biomes.push(biomes.to_owned());
        self
    }
    /// No more appear while there are this many of them within 128 blocks of a player (4 until set).
    #[must_use]
    pub const fn up_to(mut self, mobs: u32) -> Self {
        self.up_to = Some(mobs);
        self
    }
    /// About how many seconds pass between two tries for a player (120 for a creature, 10 for a monster until set). A try can find no
    /// place. A monster far from players is gone after about a minute, so a long time here means few of them.
    #[must_use]
    pub const fn every(mut self, seconds: u32) -> Self {
        self.every = Some(seconds);
        self
    }
    /// How many come at once: `.group(2..=4)` (1 until set).
    #[must_use]
    pub const fn group(mut self, mobs: std::ops::RangeInclusive<u32>) -> Self {
        self.group = (*mobs.start(), *mobs.end());
        self
    }
    /// They're there when land is first made, about this many groups in 100 chunks: 1.0 is few, 10.0 as many as vanilla's animals. Then
    /// none appear later, unless `.up_to(..)` is set too. For mobs that stay when players leave.
    #[must_use]
    pub const fn in_new_chunks(mut self, groups_in_100: f64) -> Self {
        self.new_chunks = Some(groups_in_100);
        self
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
    pub(crate) ride: Option<RideSpec>,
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
    pub(crate) spawns: Vec<Spawn>,
    pub(crate) food: Vec<String>,
}

impl Default for MobSpec {
    fn default() -> Self {
        Self {
            ride: None,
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
            spawns: Vec::new(),
            food: Vec::new(),
        }
    }
}

/// How a mob is ridden (step9l.md §9).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RideSpec {
    /// Times its own; none when its rider only sits there.
    pub(crate) speed: Option<f64>,
    pub(crate) flies: bool,
    /// How high above its feet, and how far before its middle.
    pub(crate) seats: Vec<(f32, f32)>,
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
        /// What an animal eats: an item, or a `#tag` of them. Fed, two grown ones have a young one; fed, a young one grows faster. More
        /// than one is fine.
        pub fn food(mut self, item: impl AsRef<str>) -> Self {
            self.spec.food.push(item.as_ref().to_owned());
            self
        }
        /// Has it appear by itself: `.spawn(Spawn::in_biomes("#minecraft:is_forest").up_to(2))`. A creature under the open sky, a monster in
        /// the dark, also in caves. More than one is fine, each for its own biomes.
        pub fn spawn(mut self, spawn: Spawn) -> Self {
            self.spec.spawns.push(spawn);
            self
        }
        /// A player who clicks it, not sneaking, gets on and steers it with the keys they walk with, at `speed` times its own (`.speed`). A
        /// ridden mob goes as a horse of that speed does: 0.25 at 1.0 is about 10 blocks a second, at 0.45 as fast as a player walks. It
        /// climbs whole blocks then. Sneaking gets off. Its `on_use` comes first: `true` there keeps them off (no saddle yet); young ones aren't
        /// ridden.
        pub fn rideable(mut self, speed: f64) -> Self {
            self.spec.ride.get_or_insert_default().speed = Some(speed);
            self
        }
        /// A seat: how high above its feet, and how far before its middle (below 0: behind), in blocks. The first one steers, if it's
        /// `.rideable(..)`; else they only sit there. Without any there's one, on top of it.
        pub fn seat(mut self, up: f32, forward: f32) -> Self {
            self.spec.ride.get_or_insert_default().seats.push((up, forward));
            self
        }
        /// Its rider flies it: where they look, and up with the jump key. No fall hurts it then, with a rider or without.
        pub fn flies_ridden(mut self) -> Self {
            self.spec.ride.get_or_insert_default().flies = true;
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
