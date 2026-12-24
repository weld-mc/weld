//! Places with fractions, game modes and the like (step9l.md §5): the same words for woven mods and packages.

use std::ops::{Add, Mul, Sub};

/// A place, a way or a speed, in blocks (a tick, for a speed).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    #[must_use]
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }
    /// How long it is; for a speed, how many blocks a tick.
    #[must_use]
    pub fn length(self) -> f64 {
        self.z.mul_add(self.z, self.x.mul_add(self.x, self.y * self.y)).sqrt()
    }
    /// How far another place is from here.
    #[must_use]
    pub fn distance(self, to: Self) -> f64 {
        (to - self).length()
    }
    /// The same way, one block long; nothing stays nothing. `(there - here).unit() * 0.5` pushes half a block a tick that way.
    #[must_use]
    pub fn unit(self) -> Self {
        let long = self.length();
        if long < 1.0e-9 { Self::default() } else { self * (1.0 / long) }
    }
}

impl Add for Vec3 {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl Sub for Vec3 {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl Mul<f64> for Vec3 {
    type Output = Self;
    fn mul(self, by: f64) -> Self {
        Self::new(self.x * by, self.y * by, self.z * by)
    }
}

/// How someone plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameMode {
    Survival,
    Creative,
    Adventure,
    Spectator,
}
