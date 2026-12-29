# tuile-module

Runs an author's module of a scene document: WebAssembly, in a sandbox,
metered by fuel, and deterministic. The same code runs in a window, a page
and a film.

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

License: MIT OR Apache-2.0.
