//! Connects the event cameras supported by `neuromorphic-drivers` to AugurRS.
//!
//! Cameras that send EVT 3.0 are recorded byte for byte. The iniVation cameras
//! have formats of their own and are decoded here.

mod catalog;
mod config;
mod scan;
mod session;

use augur_plugin_api::{
    export_plugin, CameraSourceCapabilitiesV1, CameraSourceDescriptorV1, CameraSourceDeviceInfoV1,
    CameraSourceDeviceV1, CameraSourcePlugin, CameraSourceSession, EventStoreHandle, HostContext,
    HostOutput, Plugin, PluginFrame, PluginStateKind, SettingItem, SettingKind, SettingsSchema,
    SettingsSection, StatusEntry,
};
use serde_json::Value;

use scan::{Found, Scanner};

const NETWORK_SETTING: &str = "search_network";
/// Switches the network search on where there are no settings, as in the CLI.
const NETWORK_VARIABLE: &str = "AUGUR_SEARCH_NETWORK_CAMERAS";

pub struct EventCamerasPlugin {
    scanner: Scanner,
}

impl Default for EventCamerasPlugin {
    fn default() -> Self {
        let scanner = Scanner::default();
        scanner.set_network(std::env::var(NETWORK_VARIABLE).is_ok_and(|value| value == "1"));
        Self { scanner }
    }
}

impl Plugin for EventCamerasPlugin {
    fn name(&self) -> &'static str {
        "Event Cameras"
    }

    fn description(&self) -> &'static str {
        "Beta: connects event cameras from iniVation, Prophesee, CenturyArks, IDS and Lucid. \
         Not yet tested with real cameras."
    }

    fn plugin_state_kind(&self) -> PluginStateKind {
        PluginStateKind::Stateless
    }

    fn reset(&mut self) {}

    fn process_frame(
        &mut self,
        _frame: &PluginFrame<'_>,
        _output: &mut HostOutput<'_>,
        _context: &mut HostContext<'_>,
        _event_store: &EventStoreHandle<'_>,
    ) {
    }

    fn settings_schema(&self) -> SettingsSchema {
        SettingsSchema {
            sections: vec![SettingsSection {
                label: "Network cameras".into(),
                description: None,
                default_open: true,
                items: vec![SettingItem {
                    key: NETWORK_SETTING.into(),
                    label: "Search for Lucid Triton cameras".into(),
                    tooltip: Some(
                        "Sends a search request to all connected networks every 10 seconds. \
                         USB cameras are found without it."
                            .into(),
                    ),
                    kind: SettingKind::Bool { default: false },
                }],
            }],
        }
    }

    fn get_setting(&self, key: &str) -> Option<Value> {
        (key == NETWORK_SETTING).then(|| self.scanner.network().into())
    }

    fn set_setting(&mut self, key: &str, value: Value) -> Result<(), String> {
        if key != NETWORK_SETTING {
            return Err(format!("unknown setting: {key}"));
        }
        let enabled = value.as_bool().ok_or("expected true or false")?;
        self.scanner.set_network(enabled);
        Ok(())
    }

    fn status_entries(&self) -> Vec<StatusEntry> {
        let cameras = self.scanner.known();
        if cameras.is_empty() {
            return vec![StatusEntry::Text("No camera found".into())];
        }
        cameras
            .iter()
            .map(|camera| StatusEntry::LabeledValue {
                label: display_name(camera),
                value: status(camera),
                color: None,
            })
            .collect()
    }
}

/// The name the camera reports, or the one of its model.
fn display_name(camera: &Found) -> String {
    camera
        .product
        .clone()
        .unwrap_or_else(|| camera.model.name().into())
}

fn status(camera: &Found) -> String {
    match &camera.problem {
        Some(problem) => problem.clone(),
        None if camera.model.tested() => "ready".into(),
        None => "ready (beta: not yet tested with this camera)".into(),
    }
}

fn device(camera: Found) -> CameraSourceDeviceV1 {
    let name = display_name(&camera);
    CameraSourceDeviceV1 {
        device_id: camera.id,
        display_name: Some(name.clone()),
        info: CameraSourceDeviceInfoV1 {
            vendor: camera.model.vendor().into(),
            model: name,
            serial: camera.serial,
            ..Default::default()
        },
        capabilities: Some(camera.model.capabilities()),
    }
}

impl CameraSourcePlugin for EventCamerasPlugin {
    fn source_descriptor(&self) -> CameraSourceDescriptorV1 {
        CameraSourceDescriptorV1 {
            driver_id: "event-cameras".into(),
            display_name: "Event Cameras".into(),
            is_virtual: false,
        }
    }

    fn source_capabilities(&self) -> CameraSourceCapabilitiesV1 {
        CameraSourceCapabilitiesV1::default()
    }

    fn list_devices(&self) -> Vec<CameraSourceDeviceV1> {
        self.scanner.devices().into_iter().map(device).collect()
    }

    fn open_source(&mut self, device_id: &str) -> Result<Box<dyn CameraSourceSession>, String> {
        let camera = self
            .scanner
            .devices()
            .into_iter()
            .find(|camera| camera.id == device_id)
            .ok_or_else(|| format!("camera {device_id} is no longer connected"))?;
        match camera.problem {
            Some(problem) => Err(problem),
            None => Ok(Box::new(session::Session::new(&camera))),
        }
    }
}

export_plugin!(EventCamerasPlugin, source);

#[cfg(test)]
mod tests;
