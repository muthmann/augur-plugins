# Augur Plugins

The standard plugins for [AugurRS](https://github.com/muthmann/augur-rs), the desktop app for event-based cameras. AugurRS offers them on its first start.

| Plugin | What it does |
|---|---|
| [Event Cameras](./plugins/event-cameras) | **Beta.** Connects cameras from iniVation, Prophesee, CenturyArks, IDS, and Lucid |
| [Hot-Pixel Detection](./plugins/hot-pixels) | Highlights pixels that keep firing and adds them to the camera's pixel mask |
| [ImageJ Bridge](./plugins/imagej-bridge) | Sends live preview frames to ImageJ or Fiji as an image stack |

All plugins need **AugurRS 3.0 or later**, Event Cameras needs **3.1 or later**.

## Install

In AugurRS, choose **Plugins ▸ Add Plugins…**, or run `augur plugins install hot-pixels imagej-bridge`.

To install without a network connection:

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

## Use Event Cameras (beta)

1. Plug the camera in. Linux needs a [udev rule](./plugins/event-cameras/README.md#set-up) first.
2. Choose the camera in the **Camera** menu and start the preview.

The [plugin's page](./plugins/event-cameras/README.md) lists the supported cameras and what each one can do. The plugin is in beta because it has not been tested with real cameras yet. The Prophesee EVK4 needs no plugin: AugurRS supports it directly.

## Use Hot-Pixel Detection

Hot pixels send events all the time, even when nothing moves. The plugin marks them in the preview.

1. Start the preview and point the camera at a calm scene.
2. Click **Mask detected pixels** on the plugin's card. The pixels appear under **Pixel Mask (DEM)** in the camera settings.
3. Click **Apply Settings** to switch them off in the camera.

If too many pixels are marked, raise **Threshold**. The camera can mask a limited number of pixels, 64 on the EVK4.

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
