//! The checks a mod's client part (`client.wasm`) must pass (design: docs/design/client.md, 8f): run by
//! `weld mod build` and the weave, again by the server when it loads a package, and (in Java) by Weld Client.
//! The Weld CLI compiles this same file (`#[path]`), so the rules are written once.
//!
//! A client part runs in the player's game, so it gets nothing but Weld Client's own functions: no WASI, no
//! imported memory or tables, no code that runs at instantiation, and limits on what it may allocate.

use wasmparser::{ExternalKind, Parser, Payload, TypeRef, Validator, WasmFeatures};

/// The module the imports come from (`weld:client/host`, any 0.1 version).
pub const HOST_MODULE: &str = "weld:client/host@0.1.";
/// The functions Weld Client offers (`crates/weld-client-mod/wit/client.wit`).
pub const HOST_FUNCTIONS: &[&str] =
    &["player", "set-hud", "set-screen", "send", "log", "subscribe-key", "subscribe-screen", "tick-every", "item-number"];
/// What a part must export: the world's functions, and its memory.
pub const EXPORTS: &[&str] = &["init", "on-key", "on-message", "on-screen", "on-tick", "memory", "cabi_realloc"];
/// The largest `client.wasm`.
pub const MAX_SIZE: usize = 8 * 1024 * 1024;
/// The largest memory a part may declare, in 64 KiB pages (64 MiB).
pub const MAX_PAGES: u64 = 1024;
/// Table entries, functions and globals at most (tables are arrays outside the memory cap).
pub const MAX_TABLE: u64 = 65_536;
pub const MAX_FUNCTIONS: u32 = 100_000;
pub const MAX_GLOBALS: u32 = 10_000;
/// A function body larger than this (bytes of WebAssembly) may be too large for the JVM, which Weld Client
/// then refuses (Chicory's `InterpreterFallback.FAIL`): `weld mod build` warns about it.
pub const BIG_FUNCTION: u64 = 16 * 1024;

/// The features a part may use: Rust's defaults for `wasm32-unknown-unknown`, which Chicory runs.
#[must_use]
pub fn features() -> WasmFeatures {
    WasmFeatures::WASM1
        | WasmFeatures::SATURATING_FLOAT_TO_INT
        | WasmFeatures::SIGN_EXTENSION
        | WasmFeatures::REFERENCE_TYPES
        | WasmFeatures::MULTI_VALUE
        | WasmFeatures::BULK_MEMORY
}

/// What a passing module looks like, for warnings.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Functions (index, body size) over `BIG_FUNCTION`.
    pub big_functions: Vec<(u32, u64)>,
}

/// Checks a client part; the error says what's wrong, for the mod's author.
pub fn check(wasm: &[u8]) -> Result<Report, String> {
    if wasm.len() > MAX_SIZE {
        return Err(format!("client.wasm is {} bytes, more than {MAX_SIZE}", wasm.len()));
    }
    Validator::new_with_features(features())
        .validate_all(wasm)
        .map_err(|e| format!("client.wasm isn't a valid WebAssembly module for Weld Client: {e}"))?;

    let mut report = Report::default();
    let (mut imported_functions, mut functions, mut globals, mut memories) = (0u32, 0u32, 0u32, 0u32);
    // Code entries come in the order of the defined functions, after the imported ones.
    let mut code_index = 0u32;
    let mut exports = Vec::new();
    for payload in Parser::new(0).parse_all(wasm) {
        match payload.map_err(|e| e.to_string())? {
            Payload::Version { encoding: wasmparser::Encoding::Component, .. } => {
                return Err("client.wasm is a component; a client part is a core module (build for wasm32-unknown-unknown)".into());
            }
            Payload::ImportSection(reader) => {
                for import in reader.into_imports() {
                    let import = import.map_err(|e| e.to_string())?;
                    let TypeRef::Func(_) = import.ty else {
                        return Err(format!("client.wasm imports `{}` `{}`, which isn't a function", import.module, import.name));
                    };
                    if !import.module.starts_with(HOST_MODULE) || !HOST_FUNCTIONS.contains(&import.name) {
                        return Err(format!(
                            "client.wasm imports `{}` `{}`; a client part may only use Weld Client's functions (no files, network or system access)",
                            import.module, import.name
                        ));
                    }
                    imported_functions += 1;
                }
            }
            Payload::FunctionSection(reader) => functions += reader.count(),
            Payload::GlobalSection(reader) => globals += reader.count(),
            Payload::TableSection(reader) => {
                for table in reader {
                    let table = table.map_err(|e| e.to_string())?;
                    if table.ty.initial > MAX_TABLE || table.ty.maximum.is_some_and(|m| m > MAX_TABLE) {
                        return Err(format!("client.wasm has a table of more than {MAX_TABLE} entries"));
                    }
                }
            }
            Payload::MemorySection(reader) => {
                for memory in reader {
                    let memory = memory.map_err(|e| e.to_string())?;
                    memories += 1;
                    if memory.shared || memory.memory64 {
                        return Err("client.wasm's memory is shared or 64-bit; a client part has one plain memory".into());
                    }
                    match memory.maximum {
                        None => {
                            return Err("client.wasm's memory has no maximum (Weld builds with `-C link-arg=--max-memory=67108864`)".into());
                        }
                        Some(m) if m > MAX_PAGES => {
                            return Err(format!("client.wasm's memory may grow to {m} pages, more than {MAX_PAGES} (64 MiB)"));
                        }
                        Some(_) => {}
                    }
                }
            }
            Payload::StartSection { .. } => {
                return Err("client.wasm has a start function, which would run as it loads; a client part starts in `init`".into());
            }
            Payload::ExportSection(reader) => {
                for export in reader {
                    let export = export.map_err(|e| e.to_string())?;
                    if matches!(export.kind, ExternalKind::Func | ExternalKind::Memory) {
                        exports.push(export.name.to_owned());
                    }
                }
            }
            Payload::CodeSectionEntry(body) => {
                let size = body.range().end - body.range().start;
                if size > BIG_FUNCTION {
                    report.big_functions.push((imported_functions + code_index, size));
                }
                code_index += 1;
            }
            _ => {}
        }
    }
    if memories != 1 {
        return Err(format!("client.wasm has {memories} memories; a client part has exactly one"));
    }
    if functions > MAX_FUNCTIONS || globals > MAX_GLOBALS {
        return Err(format!("client.wasm has {functions} functions and {globals} globals, more than {MAX_FUNCTIONS} and {MAX_GLOBALS}"));
    }
    if let Some(missing) = EXPORTS.iter().find(|e| !exports.iter().any(|x| x == *e)) {
        return Err(format!("client.wasm doesn't export `{missing}` (build it with `weld_client_mod::main!`)"));
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::{BIG_FUNCTION, check};

    /// A tiny module encoder, so each test states the one thing it changes.
    fn leb(mut n: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }

    fn name(s: &str) -> Vec<u8> {
        [leb(s.len() as u64), s.as_bytes().to_vec()].concat()
    }

    fn section(id: u8, body: &[u8]) -> Vec<u8> {
        [vec![id], leb(body.len() as u64), body.to_vec()].concat()
    }

    fn vec_of(items: &[Vec<u8>]) -> Vec<u8> {
        [leb(items.len() as u64), items.concat()].concat()
    }

    struct Module {
        imports: Vec<(String, String)>,
        memory: Vec<u8>,
        start: bool,
        exports: Vec<&'static str>,
        body: Vec<u8>,
    }

    impl Module {
        /// What `weld_client_mod::main!` builds, in miniature: one host import, one memory (max 64 MiB), the
        /// exports, every function `() -> ()` with an empty body.
        fn good() -> Self {
            Self {
                imports: vec![("weld:client/host@0.1.0".into(), "log".into())],
                memory: vec![0x01, 0x01, 0x80, 0x08], // min 1, max 1024 pages
                start: false,
                exports: vec!["init", "on-key", "on-message", "on-screen", "on-tick", "cabi_realloc"],
                body: vec![0x00, 0x0b],
            }
        }

        fn bytes(&self) -> Vec<u8> {
            let mut out = b"\0asm\x01\0\0\0".to_vec();
            out.extend(section(1, &vec_of(&[vec![0x60, 0, 0]])));
            let imports: Vec<Vec<u8>> = self.imports.iter().map(|(m, n)| [name(m), name(n), vec![0x00, 0x00]].concat()).collect();
            out.extend(section(2, &vec_of(&imports)));
            let defined = self.exports.len();
            out.extend(section(3, &vec_of(&vec![vec![0x00]; defined])));
            out.extend(section(5, &vec_of(std::slice::from_ref(&self.memory))));
            let first = self.imports.len() as u64;
            let mut exports: Vec<Vec<u8>> =
                self.exports.iter().enumerate().map(|(i, e)| [name(e), vec![0x00], leb(first + i as u64)].concat()).collect();
            exports.push([name("memory"), vec![0x02, 0x00]].concat());
            out.extend(section(7, &vec_of(&exports)));
            if self.start {
                out.extend(section(8, &leb(first)));
            }
            let body = [leb(self.body.len() as u64), self.body.clone()].concat();
            out.extend(section(10, &vec_of(&vec![body; defined])));
            out
        }
    }

    #[test]
    fn a_client_part_as_the_crate_builds_it_passes() {
        assert_eq!(check(&Module::good().bytes()), Ok(super::Report::default()));
    }

    #[test]
    fn only_weld_clients_functions_may_be_imported() {
        for (module, func) in [("wasi_snapshot_preview1", "fd_write"), ("env", "abort"), ("weld:client/host@0.1.0", "spawn"), ("weld:client/host@0.2.0", "log")] {
            let mut m = Module::good();
            m.imports = vec![(module.into(), func.into())];
            let err = check(&m.bytes()).unwrap_err();
            assert!(err.contains("may only use Weld Client's functions"), "{module} {func}: {err}");
        }
    }

    #[test]
    fn memory_must_have_a_maximum_within_the_cap_and_not_be_shared() {
        for (memory, why) in [
            (vec![0x00, 0x01], "no maximum"),
            (vec![0x01, 0x01, 0x81, 0x08], "1025 pages, more than 1024"),
            (vec![0x03, 0x01, 0x80, 0x08], "shared"),
        ] {
            let mut m = Module::good();
            m.memory = memory;
            let err = check(&m.bytes()).unwrap_err();
            assert!(err.contains(why) || err.contains("valid"), "{why}: {err}");
        }
    }

    #[test]
    fn a_start_function_is_refused() {
        let mut m = Module::good();
        m.start = true;
        assert!(check(&m.bytes()).unwrap_err().contains("start function"));
    }

    #[test]
    fn the_worlds_exports_are_required() {
        let mut m = Module::good();
        m.exports.retain(|e| *e != "on-tick");
        assert!(check(&m.bytes()).unwrap_err().contains("`on-tick`"));
    }

    #[test]
    fn components_and_garbage_are_refused() {
        assert!(check(b"\0asm\x0d\0\x01\0").is_err());
        assert!(check(b"not wasm").unwrap_err().contains("valid"));
    }

    #[test]
    fn big_functions_are_reported() {
        let mut m = Module::good();
        // Pairs of `i32.const 0; drop`, then `end`.
        m.body = [vec![0x00], [0x41, 0x00, 0x1a].repeat(usize::try_from(BIG_FUNCTION).unwrap() / 3 + 1), vec![0x0b]].concat();
        let report = check(&m.bytes()).unwrap();
        assert_eq!(report.big_functions.len(), 6);
        assert_eq!(report.big_functions[0].0, 1, "indices count the imported function first");
    }
}
