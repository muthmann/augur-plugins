use augur_plugin_api::{
    export_plugin, EventStoreHandle, ExecutionContext, FfiPixel, HostContext, HostOutput, Plugin,
    PluginActionRequest, PluginFrame, PluginInput, SettingItem, SettingKind, SettingsSchema,
    SettingsSection, StatusEntry,
};
use serde_json::{json, Value};

#[derive(Default)]
pub struct TemplatePlugin {
    threshold: u16,
    last_hits: usize,
    last_geometry: Option<(u16, u16, f64)>,
}

impl Plugin for TemplatePlugin {
    fn name(&self) -> &'static str {
        "Template Plugin"
    }

    fn description(&self) -> &'static str {
        "Starting point for a runtime-loaded AugurRS v3 (ABI v7) plugin."
    }

    fn input_kind(&self) -> PluginInput {
        PluginInput::FrameOnly
    }

    fn reset(&mut self) {
        self.last_hits = 0;
        self.last_geometry = None;
    }

    fn process_frame(
        &mut self,
        frame: &PluginFrame<'_>,
        output: &mut HostOutput<'_>,
        context: &mut HostContext<'_>,
        _event_store: &EventStoreHandle<'_>,
    ) {
        if let Some(meta) = context.stream_metadata() {
            self.last_geometry = Some((meta.sensor_width, meta.sensor_height, meta.pixel_pitch_nm));
        }

        let mut pixels = Vec::new();
        for (index, value) in frame.pixels().iter().enumerate() {
            if *value < self.threshold {
                continue;
            }
            let x = (index % frame.width() as usize) as u16;
            let y = (index / frame.width() as usize) as u16;
            pixels.push(FfiPixel { x, y });
            if pixels.len() >= 256 {
                break;
            }
        }

        self.last_hits = pixels.len();
        if !pixels.is_empty() {
            output.add_highlight_pixels(&pixels, [255, 180, 0, 160]);
        }
    }

    fn on_action(
        &mut self,
        request: &PluginActionRequest,
        _execution: &ExecutionContext,
    ) -> Result<(), String> {
        match request.action_id.as_str() {
            "reset_counter" => {
                self.reset();
                Ok(())
            }
            other => Err(format!("unknown action: {other}")),
        }
    }

    fn settings_schema(&self) -> SettingsSchema {
        SettingsSchema {
            sections: vec![SettingsSection {
                label: "Detection".into(),
                description: Some(
                    "Example declarative settings and actions exposed through the host UI.".into(),
                ),
                default_open: true,
                items: vec![
                    SettingItem {
                        key: "threshold".into(),
                        label: "Pixel threshold".into(),
                        tooltip: Some(
                            "Pixels at or above this preview count are highlighted.".into(),
                        ),
                        kind: SettingKind::I64Slider {
                            min: 0,
                            max: 4_096,
                            default: i64::from(self.threshold),
                            suffix: None,
                        },
                    },
                    SettingItem {
                        key: "reset_counter".into(),
                        label: "Reset Counter".into(),
                        tooltip: Some("Clears the last highlighted pixel count.".into()),
                        kind: SettingKind::Button { enabled: true },
                    },
                ],
            }],
        }
    }

    fn get_setting(&self, key: &str) -> Option<Value> {
        match key {
            "threshold" => Some(json!(self.threshold)),
            _ => None,
        }
    }

    fn set_setting(&mut self, key: &str, value: Value) -> Result<(), String> {
        match key {
            "threshold" => {
                let Some(value) = value.as_u64() else {
                    return Err("threshold must be an integer".into());
                };
                self.threshold =
                    u16::try_from(value.clamp(0, 4_096)).expect("clamped threshold fits in u16");
                Ok(())
            }
            _ => Err(format!("unknown setting: {key}")),
        }
    }

    fn status_entries(&self) -> Vec<StatusEntry> {
        let mut entries = vec![StatusEntry::Text(format!(
            "Last frame: {} highlighted pixels.",
            self.last_hits
        ))];
        if let Some((width, height, pitch_nm)) = self.last_geometry {
            entries.push(StatusEntry::LabeledValue {
                label: "Stream".into(),
                value: format!("{width}x{height} ({pitch_nm:.0} nm/px)"),
                color: None,
            });
        }
        entries
    }
}

export_plugin!(TemplatePlugin);

#[cfg(test)]
mod tests {
    use std::mem::size_of;

    use augur_plugin_api::{
        ActionScopePayload, ExecutionContext, Plugin, PluginActionRequest, PluginVTable,
        PLUGIN_ABI_VERSION,
    };

    use super::TemplatePlugin;

    extern "C" {
        fn augur_plugin_vtable() -> *const PluginVTable;
    }

    #[test]
    fn exported_vtable_matches_abi_v7_and_reset_action_clears_counter() {
        let vtable = unsafe { &*augur_plugin_vtable() };
        assert_eq!(vtable.abi_version, PLUGIN_ABI_VERSION);
        assert_eq!(vtable.vtable_size, size_of::<PluginVTable>());
        assert!(vtable.control_vtable.is_null());

        let mut plugin = TemplatePlugin {
            threshold: 10,
            last_hits: 42,
            last_geometry: Some((1280, 720, 4860.0)),
        };
        plugin
            .on_action(
                &PluginActionRequest {
                    request_id: 1,
                    action_id: "reset_counter".into(),
                    scope: ActionScopePayload::Plugin,
                    params: serde_json::Value::Null,
                },
                &ExecutionContext::fail_closed(),
            )
            .expect("reset_counter action should succeed");

        assert_eq!(plugin.last_hits, 0);
        assert!(plugin.last_geometry.is_none());
    }
}
