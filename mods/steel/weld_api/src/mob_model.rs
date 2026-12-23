//! Mobs' models (step9i.md): Blockbench's Bedrock file, `assets/<mod>/geo/<name>.geo.json`, read and checked at start and
//! sent to players' games as a plain list of parts. Their game only builds it.
//!
//! The file has its up up and its places from the ground's middle; the game's models have down up and start 24 pixels above
//! the ground, each part from its parent's pivot. Both turn a part the same way.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

/// The most parts of a model, turned boxes among them, and the most boxes.
const MOST_PARTS: usize = 512;
const MOST_BOXES: usize = 2048;
/// The largest picture, in pixels.
const LARGEST_TEXTURE: f64 = 4096.0;
/// How far from the middle anything may be, in pixels (16 are a block): more is a mistake in the file.
const FARTHEST: f64 = 1024.0;
/// Where the ground is in the game's models.
const GROUND: f64 = 24.0;

/// A model as the game builds it: its parts, each after its parent.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Model {
    texture: (u32, u32),
    pub(crate) parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Part {
    pub(crate) name: String,
    parent: Option<usize>,
    /// From the parent's pivot, in pixels.
    at: [f64; 3],
    /// Radians.
    turned: [f64; 3],
    boxes: Vec<ModelBox>,
}

#[derive(Debug, Clone, PartialEq)]
struct ModelBox {
    from: [f64; 3],
    size: [f64; 3],
    uv: [f64; 2],
    /// Larger by this on every side, with the same picture.
    inflate: f64,
    mirror: bool,
}

/// A bone as the file has it.
struct Bone<'a> {
    name: &'a str,
    parent: Option<&'a str>,
    pivot: [f64; 3],
    json: &'a Value,
}

impl Model {
    /// Reads a file.
    ///
    /// # Errors
    /// Everything wrong with it, each naming its bone.
    pub(crate) fn read(bytes: &[u8]) -> Result<Self, Vec<String>> {
        let one = |e: String| vec![e];
        let json: Value = serde_json::from_slice(bytes).map_err(|e| one(format!("it isn't valid JSON: {e}")))?;
        let geometry = match json.get("minecraft:geometry").and_then(Value::as_array).map(Vec::as_slice) {
            Some([geometry]) => geometry,
            Some(several) => return Err(one(format!("it has {} models, and a mob has one", several.len()))),
            None => return Err(one("it has no \"minecraft:geometry\": export it from Blockbench as a Bedrock geometry (format 1.12 or newer)".to_owned())),
        };
        let mut errors = Vec::new();
        let about = &geometry["description"];
        let mut side = |name: &str| match about[name].as_f64() {
            Some(n) if (1.0..=LARGEST_TEXTURE).contains(&n) && n.fract() == 0.0 => {
                #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a whole number from 1 to 4096")]
                let n = n as u32;
                n
            }
            _ => {
                errors.push(format!("its description needs `{name}`, a whole number from 1 to {LARGEST_TEXTURE}"));
                1
            }
        };
        let texture = (side("texture_width"), side("texture_height"));
        let bones = bones(geometry, &mut errors);
        let order = parents_first(&bones, &mut errors);
        let mut model = Self { texture, parts: Vec::new() };
        let mut place: HashMap<&str, usize> = HashMap::new();
        for bone in order.into_iter().map(|i| &bones[i]) {
            let parent = bone.parent.map(|p| (place[p], bones.iter().find(|b| b.name == p).map_or([0.0; 3], |b| b.pivot)));
            place.insert(bone.name, model.parts.len());
            model.add(bone, parent, &mut errors);
        }
        let boxes: usize = model.parts.iter().map(|p| p.boxes.len()).sum();
        if model.parts.len() > MOST_PARTS || boxes > MOST_BOXES {
            errors.push(format!("it has {} parts (bones and turned boxes) and {boxes} boxes; at most {MOST_PARTS} and {MOST_BOXES}", model.parts.len()));
        }
        if boxes == 0 && errors.is_empty() {
            errors.push("it has no boxes, so nothing would be seen".to_owned());
        }
        if errors.is_empty() { Ok(model) } else { Err(errors) }
    }

    /// Adds a bone: its straight boxes on its own part, each turned one on a part of its own, as only parts can turn.
    fn add(&mut self, bone: &Bone<'_>, parent: Option<(usize, [f64; 3])>, errors: &mut Vec<String>) {
        let mut wrong = |what: String| errors.push(format!("bone \"{}\": {what}", bone.name));
        for unknown in ["poly_mesh", "texture_meshes"] {
            if bone.json.get(unknown).is_some() {
                wrong(format!("`{unknown}` isn't something the game's models can have; use boxes"));
            }
        }
        let own = self.parts.len();
        let turned = three(bone.json, "rotation", [0.0; 3], &mut wrong).map(f64::to_radians);
        self.parts.push(Part { name: bone.name.to_owned(), parent: parent.map(|p| p.0), at: from_parent(bone.pivot, parent.map(|p| p.1)), turned, boxes: Vec::new() });
        let mirrored = bone.json["mirror"].as_bool().unwrap_or(false);
        for (i, cube) in bone.json["cubes"].as_array().map_or(&[][..], Vec::as_slice).iter().enumerate() {
            let mut wrong = |what: String| wrong(format!("box {}: {what}", i + 1));
            let turned = three(cube, "rotation", [0.0; 3], &mut wrong);
            let is_turned = turned != [0.0; 3];
            let pivot = if is_turned { three(cube, "pivot", bone.pivot, &mut wrong) } else { bone.pivot };
            let origin = three(cube, "origin", [f64::NAN; 3], &mut wrong);
            let size = three(cube, "size", [f64::NAN; 3], &mut wrong);
            if origin.iter().chain(&size).any(|n| n.is_nan()) {
                wrong("it needs `origin` and `size`".to_owned());
                continue;
            }
            if size.iter().any(|n| *n < 0.0) {
                wrong("its size is less than nothing".to_owned());
                continue;
            }
            let uv = match &cube["uv"] {
                Value::Array(at) if at.len() == 2 && at.iter().all(Value::is_number) => [at[0].as_f64().unwrap_or(0.0), at[1].as_f64().unwrap_or(0.0)],
                Value::Object(_) => {
                    wrong("it has a picture for each face; turn on Box UV in Blockbench (File, Project, UV Mode)".to_owned());
                    continue;
                }
                _ => {
                    wrong("it needs `uv`, its place in the picture".to_owned());
                    continue;
                }
            };
            let inflate = cube["inflate"].as_f64().unwrap_or(0.0);
            if uv.iter().chain([&inflate]).any(|n| n.abs() > LARGEST_TEXTURE) {
                wrong("its `uv` or `inflate` is too large".to_owned());
                continue;
            }
            let made = ModelBox {
                from: [origin[0] - pivot[0], pivot[1] - origin[1] - size[1], origin[2] - pivot[2]],
                size,
                uv,
                inflate,
                mirror: cube["mirror"].as_bool().unwrap_or(mirrored),
            };
            if is_turned {
                // `/` can't be in a bone's name, so this is nobody else's.
                let name = format!("{}/{}", bone.name, i + 1);
                let at = from_parent(pivot, Some(bone.pivot));
                self.parts.push(Part { name, parent: Some(own), at, turned: turned.map(f64::to_radians), boxes: vec![made] });
            } else {
                self.parts[own].boxes.push(made);
            }
        }
    }

    /// As the content list has it.
    pub(crate) fn json(&self) -> Value {
        let parts: Vec<Value> = self
            .parts
            .iter()
            .map(|p| {
                let boxes: Vec<Value> = p
                    .boxes
                    .iter()
                    .map(|b| json!({ "from": b.from, "size": b.size, "uv": b.uv, "inflate": b.inflate, "mirror": b.mirror }))
                    .collect();
                let mut part = json!({ "name": p.name, "at": p.at, "turned": p.turned, "boxes": boxes });
                if let Some(parent) = p.parent {
                    part["parent"] = json!(self.parts[parent].name);
                }
                part
            })
            .collect();
        json!({ "texture_width": self.texture.0, "texture_height": self.texture.1, "parts": parts })
    }
}

/// The place of a pivot in the game's model: from its parent's, or from above the ground.
fn from_parent(pivot: [f64; 3], parent: Option<[f64; 3]>) -> [f64; 3] {
    match parent {
        Some(p) => [pivot[0] - p[0], p[1] - pivot[1], pivot[2] - p[2]],
        None => [pivot[0], GROUND - pivot[1], pivot[2]],
    }
}

/// Three numbers, or what's there without them.
fn three(json: &Value, name: &str, without: [f64; 3], wrong: &mut impl FnMut(String)) -> [f64; 3] {
    let Some(value) = json.get(name) else { return without };
    let numbers = value.as_array().filter(|v| v.len() == 3).and_then(|v| Some([v[0].as_f64()?, v[1].as_f64()?, v[2].as_f64()?]));
    match numbers {
        Some(n) if n.iter().all(|n| n.abs() <= FARTHEST) => n,
        Some(_) => {
            wrong(format!("`{name}` has a number over {FARTHEST}"));
            without
        }
        None => {
            wrong(format!("`{name}` must be three numbers"));
            without
        }
    }
}

/// The bones, those with a usable and unused name.
fn bones<'a>(geometry: &'a Value, errors: &mut Vec<String>) -> Vec<Bone<'a>> {
    let mut found: BTreeMap<&str, Bone<'a>> = BTreeMap::new();
    let mut order = Vec::new();
    for json in geometry["bones"].as_array().map_or(&[][..], Vec::as_slice) {
        let Some(name) = json["name"].as_str().filter(|n| !n.is_empty() && n.len() <= 64 && !n.contains('/')) else {
            errors.push("a bone's `name` must be 1 to 64 letters, without `/`".to_owned());
            continue;
        };
        let pivot = three(json, "pivot", [0.0; 3], &mut |what| errors.push(format!("bone \"{name}\": {what}")));
        if found.contains_key(name) {
            errors.push(format!("two bones are named \"{name}\""));
        } else {
            found.insert(name, Bone { name, parent: json["parent"].as_str(), pivot, json });
            order.push(name);
        }
    }
    order.into_iter().filter_map(|name| found.remove(name)).collect()
}

/// The bones' order with each after its parent; those without a way to the top are errors and left out.
fn parents_first(bones: &[Bone<'_>], errors: &mut Vec<String>) -> Vec<usize> {
    let mut order: Vec<usize> = Vec::new();
    let mut waiting: Vec<usize> = (0..bones.len()).collect();
    loop {
        let before = waiting.len();
        waiting.retain(|&i| {
            let ready = bones[i].parent.is_none_or(|p| order.iter().any(|&o| bones[o].name == p));
            if ready {
                order.push(i);
            }
            !ready
        });
        if waiting.len() == before {
            break;
        }
    }
    for i in waiting {
        let (name, parent) = (bones[i].name, bones[i].parent.unwrap_or_default());
        errors.push(if bones.iter().any(|b| b.name == parent) {
            format!("bone \"{name}\": its parents go round in a circle, or one of them is missing")
        } else {
            format!("bone \"{name}\": its parent \"{parent}\" isn't in the file")
        });
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(bones: &str) -> Result<Model, Vec<String>> {
        Model::read(
            format!(
                r#"{{ "format_version": "1.12.0", "minecraft:geometry": [{{ "description": {{ "identifier": "geometry.x", "texture_width": 64, "texture_height": 32 }}, "bones": [{bones}] }}] }}"#
            )
            .as_bytes(),
        )
    }

    /// The pig of Bedrock's own files against the numbers of the game's pig (`QuadrupedModel`): a head at the front, a body
    /// that lies because it's turned, a leg.
    #[test]
    fn a_model_is_the_games_own_way_up() {
        let model = read(
            r#"{ "name": "leg", "parent": "body", "pivot": [-3, 6, 7], "cubes": [{ "origin": [-5, 0, 5], "size": [4, 6, 4], "uv": [0, 16], "mirror": true }] },
               { "name": "body", "pivot": [0, 13, 2], "rotation": [90, 0, 0], "cubes": [{ "origin": [-5, 7, -5], "size": [10, 16, 8], "uv": [28, 8] }] },
               { "name": "head", "pivot": [0, 12, -6], "cubes": [{ "origin": [-4, 8, -14], "size": [8, 8, 8], "uv": [0, 0], "inflate": 0.5 },
                 { "origin": [-2, 9, -15], "size": [4, 3, 1], "uv": [16, 16], "pivot": [0, 9, -15], "rotation": [0, 45, 0] }] }"#,
        )
        .unwrap();
        let names: Vec<_> = model.parts.iter().map(|p| (p.name.as_str(), p.parent)).collect();
        assert_eq!(names, [("body", None), ("head", None), ("head/2", Some(1)), ("leg", Some(0))]);
        let [body, head, snout, leg] = &model.parts[..] else { panic!("four parts") };
        assert_eq!((body.at, body.turned), ([0.0, 11.0, 2.0], [std::f64::consts::FRAC_PI_2, 0.0, 0.0]));
        assert_eq!((body.boxes[0].from, body.boxes[0].size), ([-5.0, -10.0, -7.0], [10.0, 16.0, 8.0]));
        assert_eq!((head.at, head.boxes[0].from, head.boxes[0].inflate), ([0.0, 12.0, -6.0], [-4.0, -4.0, -8.0], 0.5));
        assert_eq!((snout.at, snout.turned[1], snout.boxes[0].from), ([0.0, 3.0, -9.0], std::f64::consts::FRAC_PI_4, [-2.0, -3.0, 0.0]));
        assert_eq!((leg.at, leg.boxes[0].from, leg.boxes[0].mirror), ([-3.0, 7.0, 5.0], [-2.0, 0.0, -2.0], true));
        let json = model.json();
        assert_eq!((&json["texture_height"], &json["parts"][2]["parent"], json["parts"][0].get("parent")), (&json!(32), &json!("head"), None));
    }

    #[test]
    fn mistakes_in_a_model_are_told_together() {
        let wrong = read(
            r#"{ "name": "a", "parent": "b" }, { "name": "b", "parent": "a" }, { "name": "c", "parent": "nobody" },
               { "name": "d", "poly_mesh": {}, "cubes": [{ "origin": [0, 0, 0], "size": [1, 1, 1], "uv": { "north": {} } }, { "origin": [0, 0, 0], "uv": [0, 0] },
                 { "origin": [0, 0, 5000], "size": [1, 1, 1], "uv": [0, 0] }] },
               { "name": "d" }, { "name": "x/1" }"#,
        )
        .unwrap_err();
        for part in ["\"a\": its parents go round", "\"nobody\" isn't in the file", "poly_mesh", "box 1: it has a picture for each face", "box 2: it needs `origin`", "over 1024", "two bones", "without `/`"] {
            assert!(wrong.iter().any(|e| e.contains(part)), "{part}: {wrong:#?}");
        }
        assert!(read(r#"{ "name": "a" }"#).unwrap_err()[0].contains("no boxes"));
        assert!(Model::read(b"{}").unwrap_err()[0].contains("Bedrock geometry"));
        let many: Vec<String> = (0..600).map(|i| format!(r#"{{ "name": "b{i}" }}"#)).collect();
        assert!(read(&many.join(",")).unwrap_err()[0].contains("600 parts"));
    }
}
