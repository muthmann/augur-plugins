# augur-plugins (v3 Showcase & Template)

Clean, domain-neutral showcase plugins, template crate, and prebuilt CI release pipeline for [AugurRS](https://github.com/muthmann/augur-rs) (**Plugin ABI v7**).

## Included Crates

| Crate | Purpose |
|---|---|
| [`plugins/imagej-bridge`](./plugins/imagej-bridge) | External ABI v7 plugin streaming preview frames over TCP to ImageJ / Fiji (`AugurBridge_.jar`). |
| [`plugin-template`](./plugin-template) | Minimal ABI v7 starter plugin showing `StreamMetadata`, overlay highlights, settings, and `on_action`. |

## Quick Start (Local Development)

Place this repository next to `../augur-rs` (or set `AUGUR_RS_PATH`):

```bash
# Run tests
cargo test --workspace

# Build all runtime plugins
./scripts/build-runtime-plugins.sh --profile release

# Install into ~/.augur/plugins/
./scripts/install-built-plugins.sh --profile release --emit-manifest
```

Then open AugurRS and trigger **Plugins -> Scan for New Plugins**.

## Creating Your Own (Public or Private) Plugin Repository

1. Fork or clone this repository, or copy `plugin-template/` into `plugins/<your-plugin>/` (updating `Cargo.toml` workspace `members` and `plugins/<your-plugin>/plugin.toml` `id` / `library`).
2. Keep the CI workflow in [`.github/workflows/build-plugins.yml`](./.github/workflows/build-plugins.yml) — pushes to `main` or `v*` tags build all 4 platforms (`macos-arm64`, `macos-x86_64`, `linux-x86_64`, `windows-x86_64`) and publish `.zip` bundles with `plugins-manifest.json` and `SHA256SUMS.txt`.
3. To keep your plugins private, push your clone to a private GitHub repository; CI will produce private GitHub Releases you can install on lab machines without a Rust toolchain.
