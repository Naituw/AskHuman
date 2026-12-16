# AskHuman block patch

Source: crates.io `block` **0.1.6** (Steven Sheldon, repository `SSheldon/rust-block`). The release archive has
SHA-256 `0d8c1fef690941d3e7788d328517591fecc684c084084702d6ff1641e993699a`. The manifest, README and sources are
from that archive. The crate declares `license = "MIT"`; neither the archive nor the upstream repository ships a
license text.

## The change

`src/lib.rs` declared the runtime's block class symbol with an uninhabited type:

```rust
enum Class { }
extern { static _NSConcreteStackBlock: Class; }
```

A static of an uninhabited type can never be initialized, so rustc reports it after every build as the
future-incompatible lint `uninhabited_static` (rust-lang/rust#74840), which a later release turns into a hard
error. Only the address of the symbol is used, so the static now has the type the runtime defines it with, an
array of 32 pointers (`void *_NSConcreteStackBlock[32]` in libclosure), and the block's `isa` field takes its
address with a cast. `Class` stays as the pointee type. Layout, symbol and behavior are unchanged.

The manifest also carries `[lints.rust] warnings = "allow"`: cargo hides the compiler output of registry
dependencies but prints it for `path` dependencies such as this copy, so the 2016 code would print its warnings on
every build.

## Why it is here

`block` 0.1.6 is the last release of the crate and dates from 2016, so the fix cannot come from upstream. Its only user is
`tauri-plugin-liquid-glass` (latest 0.1.6) through `cocoa 0.26.1` and `cocoa-foundation 0.2.1`
(`cargo tree -i block@0.1.6`).

Remove this patch and the workspace exclusion once nothing depends on `block` 0.1.x any more, for example after the
liquid glass plugin moves off `cocoa`. Check with `cargo tree -i block@0.1.6`.
