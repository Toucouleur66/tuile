# tuile-module

Runs an author's module of a scene document: WebAssembly, in a sandbox,
metered by fuel, and deterministic. The native viewer and the film run it; the
page does not yet.

A camera whose `use` names a `pose-signal` module gives its picture through
`WasmSignal`. It is registered under the module's digest, like a native
implementation:

```rust,no_run
# fn bytes() -> Vec<u8> { Vec::new() }
# fn main() -> Result<(), Box<dyn std::error::Error>> {
use std::sync::Arc;
let bytes = bytes();
let digest = tuile_module::digest(&bytes);
let signal = tuile_module::WasmSignal::checked(&bytes, &digest)?;
let signals = tuile_scene::Signals::default().with(&digest, Arc::new(signal));
# let _ = signals;
# Ok(()) }
```

The interface is core WebAssembly, with no WASI and no import. A module
exports:
- `memory`;
- `tuile_alloc(len) -> ptr`;
- `tuile_init(ptr, len) -> 0 | refusal`, which is given the scene as JSON;
- `tuile_at(shown_s) -> ptr`, which returns the picture's numbers;
- optionally `tuile_places() -> names`.

The crate documentation gives the layout. Every call is metered: a module
that never ends is refused, never left to hang. The interpreter runs the
deterministic profile, so a module's numbers are the same on every target.

A module's bytes are found by their digest (`Modules`): in the stores a
host keeps, then at the address the document gives, checked on the way in
whoever gave them, and kept where they were looked for. A host's own
implementation registered under the digest is taken first. Sharing a
module is putting its bytes where a host looks (`Modules::publish`); there
is no server and no registry. The stores here are memory, a directory and
a content store; the run store of the farm and a repository's bucket have
theirs in their own crates.

License: MIT OR Apache-2.0.
