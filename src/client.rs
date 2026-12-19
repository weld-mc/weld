//! Building a mod's client part (design: docs/design/client.md, 8f): the crate named by `[client]` in
//! `mod.toml`, built for `wasm32-unknown-unknown` (a core module, no WASI) with a 64 MiB memory maximum, then
//! checked (`client_check`). `weld mod build` puts it in the package as `client.wasm`; the weave embeds it.

use anyhow::{Context, Result, bail};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use crate::client_check;
use crate::config::ClientPart;

/// Rust declares no memory maximum by default, and a dependency can't add link arguments: Weld passes it
/// to the final crate (`cargo rustc`), 64 MiB (8f-0 spike).
const MAX_MEMORY_ARG: &str = "-Clink-arg=--max-memory=67108864";
/// The longest source link.
const MAX_SOURCE: usize = 256;

/// A built and checked client part.
pub struct Built {
    pub wasm: Vec<u8>,
    /// Where cargo wrote it (the weave embeds it from there).
    pub path: PathBuf,
}

/// Checks `[client]` itself: a crate folder inside the mod's, and an `https://` source link.
pub fn check_part(id: &str, part: &ClientPart) -> Result<()> {
    let krate = Path::new(&part.krate);
    // `:` and `\` too, so `C:/x` is refused on every system, not only where it's a drive.
    if part.krate.is_empty() || part.krate.contains([':', '\\']) || krate.components().any(|c| !matches!(c, Component::Normal(_))) {
        bail!("mod `{id}`: [client] crate = {:?} must be a folder inside the mod's (like \"client\")", part.krate);
    }
    if let Some(source) = &part.source
        && (!source.starts_with("https://") || source.len() > MAX_SOURCE || source.chars().any(char::is_whitespace))
    {
        bail!("mod `{id}`: [client] source must be an https:// link of at most {MAX_SOURCE} characters");
    }
    Ok(())
}

/// Builds and checks the client part of the mod in `mod_dir`.
pub fn build(id: &str, mod_dir: &Path, part: &ClientPart) -> Result<Built> {
    check_part(id, part)?;
    let dir = mod_dir.join(&part.krate);
    if !dir.join("Cargo.toml").is_file() {
        bail!("mod `{id}`: [client] crate = {:?} has no Cargo.toml ({})", part.krate, dir.display());
    }
    let output = Command::new("cargo")
        .args(["rustc", "--release", "--lib", "--target", "wasm32-unknown-unknown", "--message-format=json-render-diagnostics", "--"])
        .arg(MAX_MEMORY_ARG)
        .current_dir(&dir)
        .stderr(std::process::Stdio::inherit())
        .output()
        .context("running cargo (is the wasm32-unknown-unknown target installed? `rustup target add wasm32-unknown-unknown`)")?;
    if !output.status.success() {
        bail!("mod `{id}`: building its client part failed");
    }
    let path = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["kind"].as_array().is_some_and(|k| k.iter().any(|k| k == "cdylib")))
        .filter_map(|m| m["filenames"].as_array()?.iter().filter_map(|f| f.as_str()).find(|f| f.ends_with(".wasm")).map(PathBuf::from))
        .next_back()
        .with_context(|| format!("mod `{id}`: cargo built no .wasm for its client part (is the crate a `cdylib`?)"))?;
    let wasm = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let report = client_check::check(&wasm).map_err(|why| anyhow::anyhow!("mod `{id}`: {why}"))?;
    for (index, size) in report.big_functions {
        eprintln!(
            "warning: mod `{id}`: client function {index} is {size} bytes of WebAssembly; Weld Client refuses a function too large for Java. Split it if players can't join."
        );
    }
    Ok(Built { wasm, path })
}

#[cfg(test)]
mod tests {
    use super::check_part;
    use crate::config::ClientPart;

    fn part(krate: &str, source: Option<&str>) -> ClientPart {
        ClientPart { krate: krate.into(), source: source.map(Into::into) }
    }

    #[test]
    fn the_crate_is_a_folder_inside_the_mod_and_the_source_an_https_link() {
        assert!(check_part("m", &part("client", Some("https://example.com/m"))).is_ok());
        assert!(check_part("m", &part("parts/client", None)).is_ok());
        for bad in ["", "../other", "/abs", "C:/x", "./client"] {
            assert!(check_part("m", &part(bad, None)).is_err(), "{bad}");
        }
        for bad in ["http://example.com", "javascript:x", "https://a b"] {
            assert!(check_part("m", &part("client", Some(bad))).is_err(), "{bad}");
        }
    }
}
