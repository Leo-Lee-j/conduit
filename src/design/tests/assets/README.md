# Game asset test fixtures

These fixtures were generated locally for regression tests; they do not represent model output.

- `potion.png`: a procedural 16 × 16 RGBA sprite with transparent pixels. Rust tests decode it with the existing `image` dependency.
- `pickup.wav`: a 100 ms, 880 Hz tone with a sine envelope; mono 16-bit PCM at 8 kHz (800 samples). Python's standard `wave` decoder verified the header and every sample when the fixture was created.
- `room.json`: a 4 × 4 tilemap with 16 px tiles; `1` is a wall, `0` is floor.

`src/design/test_assets.rs` writes the selected categories and a static HTML gallery into temporary test directories. The tests exercise discovery, snapshot preservation and handoff; they do not exercise native WebView playback or a model generation service.
