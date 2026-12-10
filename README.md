# heatel

Pure-Rust, zero-`unsafe` reader and converter for Valve's Source 2 file formats: VPK packages, compiled `*_c` resources, KV1/KV3/NTRO data, textures (to PNG/KTX2), sounds and lipsync (to WAV/MP3), models with skeletons, morphs, animations, and materials (to glTF `.glb`), particle systems (to JSON), worlds/entity lumps (to glTF), `PHYS` collision shapes, sound events, and response rules. Every reader enforces strict bounds against hostile input, is fuzzed (`fuzz/`), and builds for `wasm32-unknown-unknown` using on-demand [`Source`] / [`SliceSource`] reads.

Sibling projects: `gemdota` uses `heatel` to load and cook Dota 2 assets, and `bota`'s offline data importers use it to verify and regenerate map/item tables (`radovid`, `dotadem`, and `luagee` are sibling matchmaking, replay-parsing, and Lua-sandbox projects).

## What works today

| Source 2 format | Read as | Export / output |
|---|---|---|
| `*.vpk`, compiled `*_c`, KV3/NTRO, KV1/localization | [`Vpk`], [`Resource`], [`kv3::Value`], [`keyvalues::Kv`] | extracted bytes, JSON (`serde`) |
| `vtex_c` textures | [`Texture`] (all mip levels, block formats) | PNG, native KTX2 |
| `vsnd_c` sounds, `vsndevts_c`, `vrr_c` | [`Sound`], [`Lipsync`], [`read_sound_events`], [`read_response_rules`] | WAV, MP3 |
| `vmdl_c`, `vmat_c`, animations, sequences, `MRPH`, `vcd_c` | [`Model`], [`Material`], [`Clip`], [`read_sequences`], [`MorphSet`], [`Scene`] | `.glb` with PNG/KTX2 & morphs |
| `vcs` version 72 compiled shaders | [`Shader`] features, combo definitions, defaults, and per-variant bindings | SPIR-V and JSON layout |
| `vpcf_c` particles, `vwrld_c`/`vents_c` worlds, `PHYS` | [`System`], [`EntityLump`], [`placements`], [`Physics`] | JSON (`serde`), `.gltf` + `.bin` |
| Steam / Source 2 install discovery | [`locate`], [`find_game_dir`] | install paths |

Dota 2-specific parsers (scripts, shops, portraits, `items_game.txt`, raw tooltip scripts/localization, `GridNav`, day/night lighting zones, fog-of-war markers, terrain/water surfaces, and Dota shader/sound/anim helpers) live in the companion workspace crate `crates/heatel_dota`.

Cargo features include `encode`, enabled by default for BC1/BC3/BC4/BC5 compression via [`Texture::compressed`] and [`ExportedTexture::to_native_ktx2`], and `serde` for KV3 and particle JSON.

For glTF texture URIs ending in `.ktx2`, write the companion images with [`ExportedTexture::to_ktx2`] for Basis Universal UASTC.

## What is missing

- **Tested on Dota 2 only:** other Source 2 games may use format versions or variants that return an [`Error`] (VPK other than v1/v2, resource header other than v12, KV3 outside v1–v5, cubemap/volume/array/JPEG `vtex_c`, audio outside 8/16-bit PCM and MP3).
- **Read-only:** reads and converts Valve formats, never writes them.
- **Approximations:** materials map shader parameters via a lookup table rather than executing compiled shaders; particle systems are parsed as definitions (not simulated or rendered) with unknown classes kept as `Unsupported` ([`System::unsupported_classes`]); unsupported animation codecs are omitted.
- Pre-1.0 API (`0.2.x` on crates.io).

## Quick start

Add `heatel = "0.2"` in `Cargo.toml` (MSRV: Rust 1.88 for the library and examples):

```rust,no_run
use heatel::{DirSource, Texture, Vpk, find_game_dir};

fn main() -> Result<(), heatel::Error> {
    let game = find_game_dir(None).expect("no Dota 2 in the usual Steam places");
    let src = DirSource::new(game);
    let pak = Vpk::open(&src, "pak01_dir.vpk")?;
    for entry in pak.entries().filter(|e| e.ext() == "vtex_c").take(5) {
        let texture = Texture::parse(&pak.read(&src, entry)?)?;
        println!("{}: {}x{} {:?}", entry.path(), texture.width(), texture.height(), texture.format());
    }
    Ok(())
}
```

From a clone, build and run the CLI examples (`vpk_list`, `vpk_extract`, `model_to_gltf`, `texture_convert`, `sound_extract`, `kv3_to_json`):

```sh
cargo build --release --examples --all-features
cargo run --release --example vpk_list -- "/path/to/dota 2 beta/game/dota" models/heroes/pudge
cargo run --release --example model_to_gltf -- "/path/to/dota 2 beta/game/dota" models/heroes/pudge/pudge.vmdl_c out/ pudge_walkN_anim
```

Read the material's Vulkan shader and extract a selected variant from a local build-6997
install. The example takes the material's authored feature values and the requested render
mode. Pass additional static or dynamic combo values as `NAME=VALUE` arguments.

```sh
cargo run --release --features serde --example shader_variant -- \
  "/path/to/dota 2 beta/game/dota" materials/water/water_generic_000.vmat_c ps river \
  --mode DotaForward D_FOW=1 \
  --dictionary-source "/path/to/dota 2 beta/game/bin/linuxsteamrt64/libmaterialsystem2.so"
```

The example writes `river.spv` and `river.json`. Pass `features` as the stage to list the
modes, feature definitions, and parameter declarations. A shader name ending in `.vfx` can
also select the shader directly. `--dictionary FILE` accepts the original Zstandard dictionary
as a separate input.

## Valve assets

`heatel` ships no Valve content and is not affiliated with or endorsed by Valve Corporation (Dota 2 and Source 2 are trademarks of Valve Corporation). It reads files only from the user's own local game installation, and converted outputs remain subject to Valve's terms.

## Development

- Build & unit tests: `cargo test --profile test-release --all-features` (tests use `bevy_image`, requiring Rust 1.95+)
- Install-backed tests (ignored by default): `HEATEL_DOTA_PATH="/path/to/dota 2 beta" cargo test --release --all-features -- --ignored`
- Browser target check: `cargo check --target wasm32-unknown-unknown --all-features`
- Lint & gate: `cargo clippy --all-targets --all-features -- -D warnings`, `cargo fmt --check`, `cargo deny check`, or `tools/gate.sh`

Material channel mappings and sRGB-to-linear constants are derived from MIT-licensed [ValveResourceFormat](https://github.com/ValveResourceFormat/ValveResourceFormat); see `THIRD-PARTY-NOTICES`.

## License

MIT, see the `LICENSE` file.

<!-- API links for GitHub and crates.io; rustdoc overrides these via src/lib.rs. -->
[`Error`]: https://docs.rs/heatel/latest/heatel/enum.Error.html
[`Vpk`]: https://docs.rs/heatel/latest/heatel/vpk/struct.Vpk.html
[`Resource`]: https://docs.rs/heatel/latest/heatel/resource/struct.Resource.html
[`kv3::Value`]: https://docs.rs/heatel/latest/heatel/kv3/enum.Value.html
[`keyvalues::Kv`]: https://docs.rs/heatel/latest/heatel/keyvalues/enum.Kv.html
[`Texture`]: https://docs.rs/heatel/latest/heatel/texture/struct.Texture.html
[`Sound`]: https://docs.rs/heatel/latest/heatel/sound/struct.Sound.html
[`Lipsync`]: https://docs.rs/heatel/latest/heatel/sound/struct.Lipsync.html
[`MorphSet`]: https://docs.rs/heatel/latest/heatel/face/struct.MorphSet.html
[`Scene`]: https://docs.rs/heatel/latest/heatel/face/struct.Scene.html
[`Model`]: https://docs.rs/heatel/latest/heatel/model/struct.Model.html
[`Material`]: https://docs.rs/heatel/latest/heatel/material/struct.Material.html
[`Shader`]: https://docs.rs/heatel/latest/heatel/shader/struct.Shader.html
[`Clip`]: https://docs.rs/heatel/latest/heatel/anim/struct.Clip.html
[`read_sequences`]: https://docs.rs/heatel/latest/heatel/anim/fn.read_sequences.html
[`System`]: https://docs.rs/heatel/latest/heatel/particle/struct.System.html
[`EntityLump`]: https://docs.rs/heatel/latest/heatel/world/struct.EntityLump.html
[`placements`]: https://docs.rs/heatel/latest/heatel/world/fn.placements.html
[`Physics`]: https://docs.rs/heatel/latest/heatel/physics/struct.Physics.html
[`read_sound_events`]: https://docs.rs/heatel/latest/heatel/sound/fn.read_sound_events.html
[`read_response_rules`]: https://docs.rs/heatel/latest/heatel/talker/fn.read_response_rules.html
[`find_game_dir`]: https://docs.rs/heatel/latest/heatel/fn.find_game_dir.html
[`locate`]: https://docs.rs/heatel/latest/heatel/locate/index.html
[`Source`]: https://docs.rs/heatel/latest/heatel/source/trait.Source.html
[`SliceSource`]: https://docs.rs/heatel/latest/heatel/source/struct.SliceSource.html
[`System::unsupported_classes`]: https://docs.rs/heatel/latest/heatel/particle/struct.System.html#method.unsupported_classes
[`Texture::compressed`]: https://docs.rs/heatel/latest/heatel/texture/struct.Texture.html#method.compressed
[`ExportedTexture::to_ktx2`]: https://docs.rs/heatel/latest/heatel/export/struct.ExportedTexture.html#method.to_ktx2
[`ExportedTexture::to_native_ktx2`]: https://docs.rs/heatel/latest/heatel/export/struct.ExportedTexture.html#method.to_native_ktx2
