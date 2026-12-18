# Packages built for older `weld_api` versions

Kept as built, to test that they still load on today's server (`a_package_built_for_0_1_0_still_loads` and the 0.1.2 one in
`mods/steel/weld_api/src/package.rs`). `weld steel test` copies them in next to the freshly built test packages.

- `hello_wasm_0.1.0.weld`: `tests/packages/hello_wasm` as of tag `v0.2.1`, against `weld:api@0.1.0`.
- `hello_wasm_0.1.2.weld`: as of tag `v0.2.5`, against `weld:api@0.1.2` (no `call-random-ticks`; its random
  ticks run one call each, `a_package_built_for_0_1_2_runs_its_random_ticks_one_by_one`).

Add one each time the interface gets a new version, built from the last tag before the change.
