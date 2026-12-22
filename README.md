# Augur Plugins

General-purpose plugins for [AugurRS](https://github.com/muthmann/augur-rs), the desktop app for event-based cameras.

| Plugin | What it does |
|---|---|
| [ImageJ Bridge](./plugins/imagej-bridge) | Sends live preview frames to ImageJ or Fiji as an image stack |

All plugins need **AugurRS 3.0 or later** (plugin ABI v7).

> [!NOTE]
> AugurRS 3.0 is not released yet. The first downloads will appear here together with it, and building from source needs it too.

## Install

1. Download the zip for your system from the [releases page](https://github.com/muthmann/augur-plugins/releases): `macos-universal`, `linux-x86_64`, or `windows-x86_64`.
2. Unpack it into the plugin folder, so that each plugin has its own subfolder:
   - macOS and Linux: `~/.augur/plugins/`
   - Windows: `%USERPROFILE%\.augur\plugins\`
3. In AugurRS, choose **Plugins ▸ Scan for New Plugins**.

The plugins are not notarized by Apple. If macOS blocks one after a browser download, clear its quarantine flag:

```bash
xattr -dr com.apple.quarantine ~/.augur/plugins/imagej-bridge
```

**Updates:** use **Plugins ▸ Plugin Manager… ▸ Check Plugin Updates**, or run `augur plugins update`. AugurRS verifies every download against the release's `SHA256SUMS`.

## Use the ImageJ Bridge

1. In the plugin's settings in AugurRS, set **Plugins folder** to the `plugins` folder of your ImageJ or Fiji installation and click **Export AugurBridge_.jar**.
2. Restart ImageJ or Fiji and choose **Plugins ▸ Augur ▸ Start Bridge**.
3. Back in AugurRS, click **Connect**. Both sides use port 57294 by default.

AugurRS does not wait for ImageJ. If ImageJ can't keep up, frames are dropped and the plugin's status shows how many. The bridge is meant for looking at live data; use a recording when you need every event.

## Develop

```bash
git clone https://github.com/muthmann/augur-plugins.git
cd augur-plugins
cargo test --workspace
./scripts/install-local.sh    # build and install into ~/.augur/plugins
```

To build against a local AugurRS checkout, create `.cargo/config.toml` (ignored by git):

```toml
[patch."https://github.com/muthmann/augur-rs.git"]
augur-plugin-api = { path = "../augur-rs/augur-plugin-api" }
```

**Want to write your own plugin?** Start from the plugin template in the [AugurRS repository](https://github.com/muthmann/augur-rs), under `templates/plugin-repo`. It gives you a separate repository with its own releases.

### Release

All plugins here share one version, because AugurRS compares each installed plugin with this repository's latest release.

1. Set the new version in `Cargo.toml` and in every `plugins/*/plugin.toml`.
2. Run `./scripts/package-release.sh check`.
3. Push a matching tag, such as `v0.3.0`. The [workflow](./.github/workflows/plugins.yml) builds, checksums, and publishes everything.

## License

[MIT](./LICENSE)
