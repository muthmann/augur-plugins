# Event Cameras (beta)

Connects event cameras to AugurRS that it does not know itself. Plug a camera in, choose it in the **Camera** menu, and configure, preview, and record it like the built-in EVK4.

The plugin builds on [neuromorphic-drivers](https://github.com/neuromorphicsystems/neuromorphic-drivers) 0.19.3 and needs **AugurRS 3.1 or later**.

> **Beta: not yet tested with real cameras.** The settings and the data path are covered by automated tests, but no camera in the table has been connected so far. Check a short test recording before you rely on it. Please [report](https://github.com/muthmann/augur-plugins/issues) what works and what does not.

## Supported cameras

| Camera | Status | Pixels | Recording | ROI | Pixel mask | Triggers | Event rate limit | Sensor readings |
|---|---|---|---|---|---|---|---|---|
| CenturyArks SilkyEvCam HD and HD Lite, IDS uEye EVS (UE-39B) | beta | 1280 × 720 | `.raw` | yes | 64 pixels | yes | yes ¹ | temperature, illumination |
| Prophesee EVK3 HD | beta | 1280 × 720 | `.raw` | yes | – | – | yes ¹ | – |
| Prophesee EVK1 Gen4 | beta | 1280 × 720 | `.raw` | – | – | – | – | – |
| CenturyArks SilkyEvCam VGA (Gen3.1) | beta | 640 × 480 | `.raw` | – | – | – | – | – |
| Lucid Triton EVS (network) | beta | 1280 × 720 | `.raw` | yes | – | – | yes | temperature |
| iniVation DVXplorer | beta | 640 × 480 | `.es`, `.dat` | on the computer | on the computer | – | – | – |
| iniVation DAVIS346 | beta | 346 × 260 | `.es`, `.dat` | on the computer | on the computer | – | – | – |

¹ Applied when the camera starts.

**Status:** *beta* means that nobody has checked preview, settings, and recording with a real camera yet. A camera becomes *tested* once that is done, independently of the others.

All cameras have adjustable biases. The DAVIS346 also has a noise filter, a refractory filter, and a polarity choice; the SilkyEvCam HD and IDS cameras have a clock setting for synchronizing several cameras. Filters that discard events in the camera are off by default.

The Prophesee EVK4 needs no plugin. AugurRS supports it directly and is tested with it.

**Settings applied when the camera starts:** if you change one during the preview, AugurRS shows an error and changes nothing. Stop and start the preview to apply it. This concerns the settings marked ¹, the clock, the trigger input, and all biases of the DVXplorer.

**ROI and pixel mask "on the computer":** the camera still sends all events; the plugin discards the unwanted ones before preview and recording. This does not reduce the load on the USB connection.

## Set up

- **Linux:** allow access to the USB devices. Save this as `/etc/udev/rules.d/65-event-cameras.rules`, run `sudo udevadm control --reload-rules`, and plug the camera in again:

  ```
  SUBSYSTEM=="usb", ATTRS{idVendor}=="152a", ATTRS{idProduct}=="8419", MODE="0666"
  SUBSYSTEM=="usb", ATTRS{idVendor}=="152a", ATTRS{idProduct}=="841a", MODE="0666"
  SUBSYSTEM=="usb", ATTRS{idVendor}=="04b4", ATTRS{idProduct}=="00f4", MODE="0666"
  SUBSYSTEM=="usb", ATTRS{idVendor}=="04b4", ATTRS{idProduct}=="00f5", MODE="0666"
  SUBSYSTEM=="usb", ATTRS{idVendor}=="31f7", ATTRS{idProduct}=="0002", MODE="0666"
  SUBSYSTEM=="usb", ATTRS{idVendor}=="31f7", ATTRS{idProduct}=="0003", MODE="0666"
  SUBSYSTEM=="usb", ATTRS{idVendor}=="31f7", ATTRS{idProduct}=="0004", MODE="0666"
  SUBSYSTEM=="usb", ATTRS{idVendor}=="03fd", ATTRS{idProduct}=="5832", MODE="0666"
  SUBSYSTEM=="usb", ATTRS{idVendor}=="1409", ATTRS{idProduct}=="8e00", MODE="0666"
  ```

- **Windows:** the camera needs the WinUSB driver.
- **Lucid Triton:** enable the plugin's card in the Analysis panel and switch on **Search for Lucid Triton cameras**. It is off by default because the search sends a request to all connected networks every 10 seconds. For the command line, set `AUGUR_SEARCH_NETWORK_CAMERAS=1`.

USB cameras appear in the **Camera** menu even while the card is off. When it is on, it lists the cameras found and why one cannot be used.

## Limits

Missing in AugurRS:

- Images (APS) and motion data (IMU) of the iniVation cameras are discarded. The DAVIS346 therefore has no exposure or frame rate setting.
- The rate limit is stored with the camera's settings, but other plugins still see AugurRS's own "event rate control" field as off.

Missing in `neuromorphic-drivers` 0.19.3:

- **DVXplorer:** settings cannot change while it runs. The bias `amp` and the readout rate have no effect, and `on` and `off` only differ from 0 to 8, so the plugin does not offer more. The DVXplorer Lite is treated as a 640 × 480 camera, although it has 320 × 240 pixels.
- **SilkyEvCam VGA:** ROI and rate limit are accepted but never written to the camera, so the plugin does not offer them. Only the product version `v03.09.00C` can be opened.
- **SilkyEvCam HD and HD Lite:** only the product versions `v03.09.00C` and `v03.09.01C` can be opened.
- **IMX636 cameras:** no STC or trail filter, and no dead-time measurement.
- **EVK3, EVK1, SilkyEvCam VGA, Triton, DVXplorer, DAVIS346:** no trigger input.

Also good to know:

- The recording reports USB or network packets the computer did not fetch in time. Events a camera discards itself, for example a DAVIS346 under overload, are not reported by the drivers.
- After such a loss, timestamps of the iniVation cameras can be too early by multiples of 32.768 ms.
- AugurRS's built-in driver uses the same USB IDs as the EVK3, EVK1, and some SilkyEvCam VGA cameras and may list them a second time as an EVK4. Choose the entry of this plugin.

## Raise the driver version

The version of `neuromorphic-drivers` is pinned, because the plugin relies on which settings the library writes and when. Before raising it, compare `src/config.rs` (`needs_restart`) and `src/catalog.rs` with the new device modules.
