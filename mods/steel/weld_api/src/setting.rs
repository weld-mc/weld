//! A setting's value in a mod's hands (design: docs/design/step9e.md): the handle `Setting<T>`, and turning the
//! file's value into `T`. Compiled into `weld-mod` too (WebAssembly mods), so both forms read a value the same way;
//! it uses only `std`, `serde` and `serde_json`. The file itself, limits and commands are the server's
//! (`settings_file.rs`).

use std::cell::Cell;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// What a setting can hold: numbers, `bool`, `String`, lists, maps, and structs and enums with serde's derives.
pub trait SettingValue: Serialize + DeserializeOwned + Clone + Send + Sync + 'static {}
impl<T: Serialize + DeserializeOwned + Clone + Send + Sync + 'static> SettingValue for T {}

/// The limits of `.range(min, max)`, as the server checks them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bounds {
    Whole(i64, i64),
    Decimal(f64, f64),
}

/// A number type (for `.range`).
pub trait Number: SettingValue {
    #[doc(hidden)]
    fn bounds(min: Self, max: Self) -> Bounds;
}

macro_rules! whole {
    ($($t:ty),*) => {$(
        impl Number for $t {
            fn bounds(min: Self, max: Self) -> Bounds {
                let fit = |n: Self| i64::try_from(n).unwrap_or(i64::MAX); // only a u64 or usize can be too big
                Bounds::Whole(fit(min), fit(max))
            }
        }
    )*};
}
whole!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

impl Number for f64 {
    fn bounds(min: Self, max: Self) -> Bounds {
        Bounds::Decimal(min, max)
    }
}
impl Number for f32 {
    fn bounds(min: Self, max: Self) -> Bounds {
        // through text, so 0.1_f32 is 0.1 and not 0.10000000149
        let wide = |n: Self| n.to_string().parse().unwrap_or(f64::from(n));
        Bounds::Decimal(wide(min), wide(max))
    }
}

thread_local! {
    /// Above 0 while this thread registers mods: a setting read then is built into what's registered.
    static REGISTERING: Cell<u32> = const { Cell::new(0) };
}

/// Held while mods register on this thread.
#[derive(Debug)]
pub struct Registering(());

impl Registering {
    pub fn start() -> Self {
        REGISTERING.set(REGISTERING.get() + 1);
        Self(())
    }
}

impl Drop for Registering {
    fn drop(&mut self) {
        REGISTERING.set(REGISTERING.get().saturating_sub(1));
    }
}

/// Runs `f` with reads not counted as start settings' (a `.check`, Weld's own reads).
pub fn not_registering<R>(f: impl FnOnce() -> R) -> R {
    struct Back(u32);
    impl Drop for Back {
        fn drop(&mut self) {
            REGISTERING.set(self.0);
        }
    }
    let _back = Back(REGISTERING.replace(0));
    f()
}

struct Slot<T> {
    value: RwLock<Arc<T>>,
    /// Read while registering: what's registered depends on it, so a change waits for the next start.
    at_start: AtomicBool,
}

/// A setting a mod declared (`Registrar::setting`): one value for the whole server, from the mod's file in
/// `config/weld/`. Copy it into any hook and `get()` it there.
pub struct Setting<T: 'static>(&'static Slot<T>);

impl<T> Clone for Setting<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Setting<T> {}

impl<T: fmt::Debug> fmt::Debug for Setting<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Setting").field(&self.0.value.read().unwrap_or_else(PoisonError::into_inner)).finish()
    }
}

impl<T: 'static> Setting<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(Box::leak(Box::new(Slot { value: RwLock::new(Arc::new(value)), at_start: AtomicBool::new(false) })))
    }

    fn current(&self) -> Arc<T> {
        if REGISTERING.get() > 0 {
            self.0.at_start.store(true, Ordering::Relaxed);
        }
        Arc::clone(&self.0.value.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Its value now. Read in `register`, it's the value the server started with, and a change to it waits for the
    /// next start; read in a hook, it's always the newest.
    #[must_use]
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        (*self.current()).clone()
    }

    /// Its value without copying it, for lists and maps: `banned.with(|b| b.contains(&name))`.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        f(&self.current())
    }
}

/// A setting's rule in the mod's own words (`.check`).
pub(crate) type Check<T> = Box<dyn Fn(&T) -> Result<(), String> + Send + Sync>;

/// A declared setting without its type: what checks and changes its value. Values are JSON text, as the mod read
/// them (so a caller can tell which of the file's keys it didn't know).
pub(crate) trait Keep: Send + Sync {
    /// Checks a new value without taking it over (woven mods' from 9e-2).
    #[allow(dead_code)]
    fn check(&self, json: &str) -> Result<String, String>;
    fn set(&self, json: &str) -> Result<String, String>;
    /// Whether it was read while registering.
    fn read_at_start(&self) -> bool;
}

pub(crate) struct Kept<T: 'static> {
    pub(crate) setting: Setting<T>,
    /// The default as JSON, to fill in fields the file's value lacks.
    pub(crate) default: Value,
    pub(crate) check: Option<Check<T>>,
}

impl<T: SettingValue> Kept<T> {
    fn read(&self, json: &str) -> Result<(T, String), String> {
        let (value, text) = read(json, &self.default)?;
        if let Some(check) = &self.check {
            not_registering(|| check(&value))?;
        }
        Ok((value, text))
    }
}

impl<T: SettingValue> Keep for Kept<T> {
    fn check(&self, json: &str) -> Result<String, String> {
        self.read(json).map(|(_, text)| text)
    }
    fn set(&self, json: &str) -> Result<String, String> {
        let (value, text) = self.read(json)?;
        *self.setting.0.value.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(value);
        Ok(text)
    }
    fn read_at_start(&self) -> bool {
        self.setting.0.at_start.load(Ordering::Relaxed)
    }
}

/// A default as JSON, if a settings file can hold it and it reads back. An empty `Option` field is left out.
pub(crate) fn encode<T: SettingValue>(default: &T) -> Result<Value, String> {
    // as text first: that writes 0.4_f32 as 0.4
    let text = serde_json::to_string(default).map_err(|e| format!("its default can't be written to a settings file: {e}"))?;
    let mut value: Value = serde_json::from_str(&text).map_err(|e| format!("its default can't be written to a settings file: {e}"))?;
    if !without_nulls(&mut value) {
        return Err("its default is or lists a `None`, NaN or infinity, which a settings file can't hold".to_owned());
    }
    serde_json::from_value::<T>(value.clone())
        .map_err(|e| format!("its default doesn't read back from a settings file (a NaN, or a field left out?): {e}"))?;
    Ok(value)
}

/// Takes empty fields out; false if the value itself or one in a list is empty (TOML has no null).
fn without_nulls(value: &mut Value) -> bool {
    match value {
        Value::Null => false,
        Value::Array(list) => list.iter_mut().all(without_nulls),
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().all(without_nulls)
        }
        _ => true,
    }
}

/// The file's value as `T`, and as the mod read it. A struct may lack fields a newer version of the mod added: those
/// serde needs are filled in from the default, and only those (a key taken out of a map stays out).
fn read<T: SettingValue>(json: &str, default: &Value) -> Result<(T, String), String> {
    let value: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let read = match serde_json::from_value::<T>(value.clone()) {
        Ok(read) => read,
        Err(first) => filled(value, default).ok_or_else(|| first.to_string())?,
    };
    let text = serde_json::to_string(&read).map_err(|e| e.to_string())?;
    Ok((read, text))
}

fn filled<T: SettingValue>(mut value: Value, default: &Value) -> Option<T> {
    let mut added = Vec::new();
    fill(&mut value, default, &mut Vec::new(), &mut added);
    if added.is_empty() {
        return None;
    }
    let mut read = serde_json::from_value::<T>(value.clone()).ok()?;
    for path in added {
        let mut without = value.clone();
        take(&mut without, &path);
        if let Ok(r) = serde_json::from_value::<T>(without.clone()) {
            (value, read) = (without, r);
        }
    }
    Some(read)
}

fn fill(value: &mut Value, default: &Value, at: &mut Vec<String>, added: &mut Vec<Vec<String>>) {
    let (Value::Object(have), Value::Object(all)) = (value, default) else { return };
    for (key, default) in all {
        at.push(key.clone());
        match have.get_mut(key) {
            Some(v) => fill(v, default, at, added),
            None => {
                have.insert(key.clone(), default.clone());
                added.push(at.clone());
            }
        }
        at.pop();
    }
}

fn take(value: &mut Value, path: &[String]) {
    let Some((last, parents)) = path.split_last() else { return };
    let parent = parents.iter().try_fold(value, |v, key| v.get_mut(key));
    if let Some(Value::Object(map)) = parent {
        map.remove(last);
    }
}
