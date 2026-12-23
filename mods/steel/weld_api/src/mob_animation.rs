//! Mobs' animations (step9i.md): Blockbench's Bedrock file, `assets/<mod>/animations/<name>.animation.json`, read and checked at
//! start and sent to players' games as keyframes in the game's own form. The numbers mean the same there: degrees, pixels
//! with up as up, and a size of 1.

use serde_json::{Value, json};

use super::mob_model::Model;

/// The most animations of a mob, and the most keyframes of one.
const MOST_ANIMATIONS: usize = 128;
const MOST_KEYS: usize = 8192;
/// The longest one, in seconds, and the largest number in one.
const LONGEST: f64 = 600.0;
const LARGEST: f64 = 100_000.0;
/// What a part can do. The game's own words.
const CHANNELS: [&str; 3] = ["rotation", "position", "scale"];
/// Settings of an animation or a bone that would change it and aren't read.
const NOT_READ: [&str; 9] = [
    "anim_time_update", "blend_weight", "start_delay", "loop_delay", "override_previous_animation", "relative_to", "particle_effects", "sound_effects", "timeline",
];

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Animation {
    /// `walk` of `animation.ruby_golem.walk`.
    pub(crate) name: String,
    pub(crate) seconds: f64,
    pub(crate) loops: bool,
    /// Stays as it ends (`hold_on_last_frame`).
    pub(crate) holds: bool,
    moves: Vec<Move>,
}

/// What one part does in one way.
#[derive(Debug, Clone, PartialEq)]
struct Move {
    part: String,
    channel: &'static str,
    keys: Vec<Key>,
}

/// Its value coming to this moment and going from it.
#[derive(Debug, Clone, PartialEq)]
struct Key {
    at: f64,
    before: [f64; 3],
    after: [f64; 3],
    how: How,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Straight,
    Smooth,
    /// Stays as it is until the next one.
    Step,
}

impl Animation {
    /// Reads a file's animations, for a mob with this model.
    ///
    /// # Errors
    /// Everything wrong with it, each naming its animation and bone.
    pub(crate) fn read(bytes: &[u8], model: &Model) -> Result<Vec<Self>, Vec<String>> {
        let json: Value = serde_json::from_slice(bytes).map_err(|e| vec![format!("it isn't valid JSON: {e}")])?;
        let Some(list) = json["animations"].as_object() else {
            return Err(vec!["it has no \"animations\": export them from Blockbench as Bedrock animations".to_owned()]);
        };
        let mut errors = Vec::new();
        let mut all: Vec<Self> = Vec::new();
        for (full, json) in list {
            let name = full.rsplit('.').next().unwrap_or(full);
            if name.is_empty() || name.len() > 64 {
                errors.push(format!("\"{full}\": the last part of its name must be 1 to 64 letters"));
            } else if all.iter().any(|a| a.name == name) {
                errors.push(format!("two animations are named \"{name}\" (the part after the last dot counts)"));
            } else {
                all.push(Self::one(name, json, model, &mut |what| errors.push(format!("\"{name}\": {what}"))));
            }
        }
        if all.len() > MOST_ANIMATIONS {
            errors.push(format!("it has {} animations; at most {MOST_ANIMATIONS}", all.len()));
        }
        if errors.is_empty() { Ok(all) } else { Err(errors) }
    }

    fn one(name: &str, json: &Value, model: &Model, wrong: &mut dyn FnMut(String)) -> Self {
        not_read(json, wrong);
        let mut moves = Vec::new();
        for (bone, json) in json["bones"].as_object().into_iter().flatten() {
            let wrong = &mut |what: String| wrong(format!("bone \"{bone}\": {what}"));
            if !model.parts.iter().any(|p| p.name == *bone) {
                wrong("the model has no such bone".to_owned());
                continue;
            }
            not_read(json, wrong);
            for channel in CHANNELS {
                if let Some(json) = json.get(channel) {
                    let keys = keys(json, &mut |what| wrong(format!("{channel}: {what}")));
                    if !keys.is_empty() {
                        moves.push(Move { part: bone.clone(), channel, keys });
                    }
                }
            }
        }
        let count: usize = moves.iter().map(|m| m.keys.len()).sum();
        if count > MOST_KEYS {
            wrong(format!("it has {count} keyframes; at most {MOST_KEYS}"));
        }
        let last = moves.iter().filter_map(|m| m.keys.last()).map(|k| k.at).fold(0.0, f64::max);
        let seconds = json["animation_length"].as_f64().unwrap_or(last);
        if !(0.0..=LONGEST).contains(&seconds) {
            wrong(format!("`animation_length` is {seconds}; at most {LONGEST} seconds"));
        }
        // One that holds a pose has no length of its own; the game divides by it.
        Self { name: name.to_owned(), seconds: seconds.max(0.05), loops: json["loop"] == Value::Bool(true), holds: json["loop"] == "hold_on_last_frame", moves }
    }

    /// As the content list has it.
    pub(crate) fn json(&self) -> Value {
        let moves: Vec<Value> = self
            .moves
            .iter()
            .map(|m| {
                let keys: Vec<Value> = m
                    .keys
                    .iter()
                    .map(|k| {
                        let mut key = json!({ "at": k.at, "to": k.before, "smooth": k.how == How::Smooth });
                        if k.after != k.before {
                            key["then"] = json!(k.after);
                        }
                        key
                    })
                    .collect();
                json!({ "part": m.part, "channel": m.channel, "keys": keys })
            })
            .collect();
        json!({ "name": self.name, "seconds": self.seconds, "loops": self.loops, "holds": self.holds, "moves": moves })
    }
}

fn not_read(json: &Value, wrong: &mut dyn FnMut(String)) {
    for word in NOT_READ {
        if json.get(word).is_some_and(|v| *v != Value::Bool(false)) {
            wrong(format!("`{word}` isn't read by Weld; take it out"));
        }
    }
}

/// A channel's keyframes in order: one value for all of it, or a value for each moment.
fn keys(json: &Value, wrong: &mut dyn FnMut(String)) -> Vec<Key> {
    let moments = match json.as_object() {
        Some(o) if !o.contains_key("vector") && !o.contains_key("post") && !o.contains_key("pre") => o,
        _ => {
            return value(json, wrong).map(|v| Key { at: 0.0, before: v, after: v, how: How::Straight }).into_iter().collect();
        }
    };
    let mut keys = Vec::new();
    for (at, json) in moments {
        let Some(at) = at.parse::<f64>().ok().filter(|t| (0.0..=LONGEST).contains(t)) else {
            wrong(format!("\"{at}\" isn't a moment in seconds, from 0 to {LONGEST}"));
            continue;
        };
        let wrong = &mut |what: String| wrong(format!("at {at}: {what}"));
        let how = match json["lerp_mode"].as_str() {
            None | Some("linear") => How::Straight,
            Some("catmullrom") => How::Smooth,
            Some("step") => How::Step,
            Some(other) => {
                wrong(format!("`{other}` between keyframes isn't something the game can do; use linear, smooth or step"));
                continue;
            }
        };
        let side = |name: &str| json.get(name);
        let pair = match (side("pre"), side("post")) {
            (Some(pre), Some(post)) => value(pre, wrong).zip(value(post, wrong)),
            (Some(only), None) | (None, Some(only)) => value(only, wrong).map(|v| (v, v)),
            (None, None) => value(json, wrong).map(|v| (v, v)),
        };
        if let Some((before, after)) = pair {
            keys.push(Key { at, before, after, how });
        }
    }
    keys.sort_by(|a, b| a.at.total_cmp(&b.at));
    // The game asks the later of two how to come from the earlier, and Blockbench writes it on either.
    for i in 1..keys.len() {
        let from = keys[i - 1].clone();
        match from.how {
            How::Step => {
                keys[i].before = from.after;
                if keys[i].how == How::Smooth {
                    keys[i].how = How::Straight;
                }
            }
            How::Smooth if keys[i].how == How::Straight => keys[i].how = How::Smooth,
            _ => {}
        }
    }
    keys
}

/// Three numbers, or one for all three. A formula (Molang) is a text, and refused.
fn value(json: &Value, wrong: &mut dyn FnMut(String)) -> Option<[f64; 3]> {
    let json = json.get("vector").unwrap_or(json);
    let number = |v: &Value| match v {
        Value::String(text) => text.trim().parse::<f64>().map_err(|_| format!("\"{text}\" is a formula, which Weld can't work out; use keyframes with numbers")),
        other => other.as_f64().ok_or_else(|| "it needs a number, or three".to_owned()),
    };
    let read = match json {
        Value::Array(three) if three.len() == 3 => number(&three[0]).and_then(|x| Ok([x, number(&three[1])?, number(&three[2])?])),
        one => number(one).map(|n| [n; 3]),
    };
    match read {
        Ok(v) if v.iter().all(|n| n.abs() <= LARGEST) => Some(v),
        Ok(_) => {
            wrong(format!("a number over {LARGEST}"));
            None
        }
        Err(why) => {
            wrong(why);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(animations: &str) -> Result<Vec<Animation>, Vec<String>> {
        let model = br#"{ "minecraft:geometry": [{ "description": { "texture_width": 16, "texture_height": 16 },
            "bones": [{ "name": "leg", "cubes": [{ "origin": [0, 0, 0], "size": [1, 1, 1], "uv": [0, 0] }] }] }] }"#;
        Animation::read(format!(r#"{{ "animations": {{ {animations} }} }}"#).as_bytes(), &Model::read(model).unwrap())
    }

    #[test]
    fn animations_become_keyframes() {
        let all = read(
            r#""animation.golem.walk": { "loop": true, "animation_length": 1.0, "bones": { "leg": {
                 "rotation": { "0.5": { "post": [-30, 0, 0], "lerp_mode": "catmullrom" }, "0.0": ["30", 0, 0], "1.0": { "pre": [30, 0, 0], "post": [0, 0, 5] } },
                 "scale": 2 } } },
               "death": { "loop": "hold_on_last_frame", "bones": { "leg": { "position": { "0": { "vector": [0, 1, 0], "lerp_mode": "step" }, "0.75": [0, -8, 0] } } } }"#,
        )
        .unwrap();
        let find = |name: &str| all.iter().find(|a| a.name == name).unwrap();
        let walk = find("walk");
        assert_eq!((walk.seconds, walk.loops, walk.moves.len()), (1.0, true, 2));
        let turns: Vec<_> = walk.moves[0].keys.iter().map(|k| (k.at, k.before[0], k.after, k.how == How::Smooth)).collect();
        assert_eq!(turns, [(0.0, 30.0, [30.0, 0.0, 0.0], false), (0.5, -30.0, [-30.0, 0.0, 0.0], true), (1.0, 30.0, [0.0, 0.0, 5.0], true)]);
        assert_eq!((walk.moves[1].channel, walk.moves[1].keys[0].before), ("scale", [2.0; 3]));
        // A step: it comes to the next moment as it was, and jumps there.
        let death = find("death");
        assert_eq!((death.seconds, death.loops, death.holds), (0.75, false, true));
        assert_eq!((death.moves[0].keys[1].before, death.moves[0].keys[1].after), ([0.0, 1.0, 0.0], [0.0, -8.0, 0.0]));
        let json = walk.json();
        assert_eq!((&json["moves"][0]["keys"][2]["then"], json["moves"][0]["keys"][1].get("then")), (&json!([0.0, 0.0, 5.0]), None));
    }

    #[test]
    fn mistakes_in_animations_are_told_together() {
        let wrong = read(
            r#""a.walk": { "blend_weight": "query.x", "bones": { "arm": {}, "leg": { "rotation": ["math.sin(query.anim_time)", 0, 0],
                 "position": { "x": [0, 0, 0], "0.5": { "post": [0, 0, 0], "lerp_mode": "bezier" }, "0.6": [1, 2] } } } },
               "b.walk": {}, "long": { "animation_length": 5000 }"#,
        )
        .unwrap_err();
        for part in ["`blend_weight`", "\"arm\": the model has no such bone", "is a formula", "\"x\" isn't a moment", "`bezier`", "a number, or three", "two animations", "at most 600"] {
            assert!(wrong.iter().any(|e| e.contains(part)), "{part}: {wrong:#?}");
        }
        assert!(Animation::read(b"{}", &Model::read(br#"{ "minecraft:geometry": [{ "description": { "texture_width": 1, "texture_height": 1 }, "bones": [{ "name": "a", "cubes": [{ "origin": [0,0,0], "size": [1,1,1], "uv": [0,0] }] }] }] }"#).unwrap()).unwrap_err()[0].contains("animations"));
    }
}
