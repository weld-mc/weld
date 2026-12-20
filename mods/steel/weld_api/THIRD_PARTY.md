# Third-party files in weld_api

## Fabric's conventional tags (`data/c/tags/`)

The `c:` tag files under `data/c/tags/` are copied unchanged from Fabric API's `fabric-convention-tags-v2`
module (`src/generated/resources/data/c/tags/`), version `0.169.0+26.3` (commit
`45a89ffcc529960aec8fe52bb0b63b5da21eb50b`), https://github.com/FabricMC/fabric.

Copyright (c) FabricMC. Licensed under the Apache License, Version 2.0 (see `LICENSE-APACHE` at the root of
this repository).

Weld reads them like any mod's tag files (api.md 9a): SteelMC keeps the `c:` tags as flat lists, and these
files give them their includes (`c:ores` includes `#c:ores/iron`, ...), so a mod's entries reach the tags
that include theirs.

To update: copy the folder from the Fabric API version matching the server's Minecraft version, and run
`weld steel test` (the tag tests compare the result with the server's own lists).
