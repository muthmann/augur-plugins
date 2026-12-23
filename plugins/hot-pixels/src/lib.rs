//! Finds pixels that keep firing regardless of the scene, highlights them on
//! the preview, and can add them to the camera's hardware pixel mask.

mod detector;

use augur_plugin_api::{
    export_control_plugin, AnalysisSeverity, ControlPlugin, EventStoreHandle, ExecutionContext,
    FfiPixel, HostCommand, HostCommandOutcome, HostCommandRequest, HostContext, HostOutput, Plugin,
    PluginActionRequest, PluginControlContext, PluginFrame, SettingItem, SettingKind,
    SettingsSchema, SettingsSection, StatusEntry,
};
use serde_json::{json, Value};

use detector::{Detector, Settings};

const HIGHLIGHT_COLOR: [u8; 4] = [255, 32, 32, 160];
const MASK_ACTION: &str = "mask_detected";

#[derive(Default)]
pub struct HotPixelPlugin {
    detector: Detector,
    /// Pixels waiting to be sent to the host at the next control tick.
    to_mask: Option<Vec<(u16, u16)>>,
    last_request_id: u64,
    mask_status: Option<String>,
}

impl HotPixelPlugin {
    fn next_request(&mut self) -> Option<HostCommandRequest> {
        let pixels = self.to_mask.take()?;
        self.last_request_id += 1;
        Some(HostCommandRequest {
            request_id: self.last_request_id,
            command: HostCommand::AddToPixelMask { pixels },
        })
    }

    fn note_outcome(&mut self, outcome: &HostCommandOutcome) {
        self.mask_status = match outcome {
            HostCommandOutcome::PixelMaskUpdated {
                added,
                already_masked,
                over_limit,
            } => {
                let mut text = format!("{added} added, {already_masked} already masked");
                if *over_limit > 0 {
                    text.push_str(&format!(", {over_limit} did not fit"));
                }
                Some(text)
            }
            HostCommandOutcome::Rejected { message, .. } => Some(message.clone()),
            _ => return,
        };
    }
}

impl Plugin for HotPixelPlugin {
    fn name(&self) -> &'static str {
        "Hot-Pixel Detection"
    }

    fn description(&self) -> &'static str {
        "Highlights pixels that fire far more often than the rest."
    }

    fn reset(&mut self) {
        self.detector.reset();
        self.mask_status = None;
    }

    fn process_frame(
        &mut self,
        frame: &PluginFrame<'_>,
        output: &mut HostOutput<'_>,
        _context: &mut HostContext<'_>,
        _event_store: &EventStoreHandle<'_>,
    ) {
        self.detector.process(frame.width(), frame.pixels());
        let detected = self.detector.detected();
        if detected.is_empty() {
            return;
        }

        let pixels: Vec<FfiPixel> = detected.iter().map(|&(x, y)| FfiPixel { x, y }).collect();
        output.add_highlight_pixels(&pixels, HIGHLIGHT_COLOR);
        let severity = match detected.len() {
            0..=5 => AnalysisSeverity::Info,
            6..=20 => AnalysisSeverity::Warning,
            _ => AnalysisSeverity::Error,
        };
        let message = match detected.len() {
            1 => "1 suspected hot pixel".to_owned(),
            count => format!("{count} suspected hot pixels"),
        };
        output.add_warning(self.name(), severity, &message);
    }

    fn on_action(
        &mut self,
        request: &PluginActionRequest,
        execution: &ExecutionContext,
    ) -> Result<(), String> {
        if request.action_id != MASK_ACTION {
            return Err(format!("unknown action: {}", request.action_id));
        }
        if !execution.hardware_effects_allowed() {
            return Err("Pixels can be masked only with a live camera, not in a replay.".into());
        }
        if self.detector.detected().is_empty() {
            return Err("No hot pixels are detected right now.".into());
        }
        self.to_mask = Some(self.detector.detected().to_vec());
        Ok(())
    }

    fn settings_schema(&self) -> SettingsSchema {
        let defaults = Settings::default();
        SettingsSchema {
            sections: vec![SettingsSection {
                label: "Detection".into(),
                description: None,
                default_open: true,
                items: vec![
                    SettingItem {
                        key: "smoothing_frames".into(),
                        label: "Smoothing".into(),
                        tooltip: Some(
                            "How many frames the average covers. More frames flicker less but \
                             react more slowly."
                                .into(),
                        ),
                        kind: SettingKind::I64Slider {
                            min: i64::from(*Settings::SMOOTHING_FRAMES.start()),
                            max: i64::from(*Settings::SMOOTHING_FRAMES.end()),
                            default: i64::from(defaults.smoothing_frames),
                            suffix: Some("frames".into()),
                        },
                    },
                    SettingItem {
                        key: "threshold_factor".into(),
                        label: "Threshold".into(),
                        tooltip: Some(
                            "A pixel counts as hot when it fires this many times more often than \
                             the average pixel and the pixels around it."
                                .into(),
                        ),
                        kind: SettingKind::F64Slider {
                            min: f64::from(*Settings::THRESHOLD_FACTOR.start()),
                            max: f64::from(*Settings::THRESHOLD_FACTOR.end()),
                            default: f64::from(defaults.threshold_factor),
                            suffix: Some("× average".into()),
                        },
                    },
                    SettingItem {
                        key: "min_events".into(),
                        label: "Minimum events".into(),
                        tooltip: Some(
                            "A pixel with fewer events per frame is never counted as hot.".into(),
                        ),
                        kind: SettingKind::I64Slider {
                            min: i64::from(*Settings::MIN_EVENTS.start()),
                            max: i64::from(*Settings::MIN_EVENTS.end()),
                            default: i64::from(defaults.min_events),
                            suffix: Some("per frame".into()),
                        },
                    },
                    SettingItem {
                        key: MASK_ACTION.into(),
                        label: "Mask detected pixels".into(),
                        tooltip: Some(
                            "Adds the highlighted pixels to the pixel mask in the camera \
                             settings. Click Apply there to switch them off."
                                .into(),
                        ),
                        kind: SettingKind::Button {
                            enabled: !self.detector.detected().is_empty(),
                        },
                    },
                ],
            }],
        }
    }

    fn get_setting(&self, key: &str) -> Option<Value> {
        let settings = self.detector.settings;
        match key {
            "smoothing_frames" => Some(json!(settings.smoothing_frames)),
            "threshold_factor" => Some(json!(settings.threshold_factor)),
            "min_events" => Some(json!(settings.min_events)),
            _ => None,
        }
    }

    fn set_setting(&mut self, key: &str, value: Value) -> Result<(), String> {
        let number = value
            .as_f64()
            .ok_or_else(|| format!("{key} must be a number"))? as f32;
        let settings = &mut self.detector.settings;
        match key {
            "smoothing_frames" => {
                let range = Settings::SMOOTHING_FRAMES;
                settings.smoothing_frames = (number as u16).clamp(*range.start(), *range.end());
            }
            "threshold_factor" => {
                let range = Settings::THRESHOLD_FACTOR;
                settings.threshold_factor = number.clamp(*range.start(), *range.end());
            }
            "min_events" => {
                let range = Settings::MIN_EVENTS;
                settings.min_events = (number as u16).clamp(*range.start(), *range.end());
            }
            _ => return Err(format!("unknown setting: {key}")),
        }
        Ok(())
    }

    fn status_entries(&self) -> Vec<StatusEntry> {
        let entry = |label: &str, value: String| StatusEntry::LabeledValue {
            label: label.into(),
            value,
            color: None,
        };
        let mut entries = vec![entry(
            "Hot pixels in the last frame",
            self.detector.detected().len().to_string(),
        )];
        if let Some(status) = &self.mask_status {
            entries.push(entry("Pixel mask", status.clone()));
        }
        entries
    }
}

impl ControlPlugin for HotPixelPlugin {
    fn process_control(&mut self, context: &mut PluginControlContext<'_>) {
        let outcome = context
            .inbox()
            .host_replies
            .iter()
            .rfind(|reply| reply.request_id == self.last_request_id)
            .map(|reply| reply.outcome.clone());
        if let Some(outcome) = outcome {
            self.note_outcome(&outcome);
        }
        if let Some(request) = self.next_request() {
            if let Err(error) = context.request_host(&request) {
                self.mask_status = Some(error);
            }
        }
    }
}

export_control_plugin!(HotPixelPlugin);

#[cfg(test)]
mod tests {
    use augur_plugin_api::{ActionScopePayload, ExecutionMode};

    use super::*;

    fn press_mask(plugin: &mut HotPixelPlugin, mode: ExecutionMode) -> Result<(), String> {
        plugin.on_action(
            &PluginActionRequest {
                request_id: 1,
                action_id: MASK_ACTION.into(),
                scope: ActionScopePayload::Plugin,
                params: Value::Null,
            },
            &ExecutionContext {
                mode,
                effects_allowed: mode == ExecutionMode::LiveCapture,
                session_id: None,
            },
        )
    }

    fn plugin_with_hot_pixel() -> HotPixelPlugin {
        let mut plugin = HotPixelPlugin::default();
        let mut counts = vec![0; 16];
        counts[6] = 200;
        plugin.detector.process(4, &counts);
        assert_eq!(plugin.detector.detected(), [(2, 1)]);
        plugin
    }

    #[test]
    fn the_manifest_declares_the_command_the_plugin_uses() {
        assert!(include_str!("../plugin.toml").contains(r#"host_commands = ["add_to_pixel_mask"]"#));
    }

    #[test]
    fn masking_sends_each_press_once() {
        let mut plugin = plugin_with_hot_pixel();
        press_mask(&mut plugin, ExecutionMode::LiveCapture).unwrap();

        let request = plugin.next_request().expect("one request");
        assert_eq!(
            request.command,
            HostCommand::AddToPixelMask {
                pixels: vec![(2, 1)]
            }
        );
        assert!(plugin.next_request().is_none());

        press_mask(&mut plugin, ExecutionMode::LiveCapture).unwrap();
        assert_ne!(
            plugin.next_request().unwrap().request_id,
            request.request_id
        );
    }

    #[test]
    fn masking_needs_a_live_camera_and_a_detection() {
        let mut plugin = plugin_with_hot_pixel();
        assert!(press_mask(&mut plugin, ExecutionMode::Replay).is_err());
        plugin.reset();
        assert!(press_mask(&mut plugin, ExecutionMode::LiveCapture).is_err());
        assert!(plugin.next_request().is_none());
    }

    #[test]
    fn settings_round_trip_and_stay_in_range() {
        let mut plugin = HotPixelPlugin::default();
        for section in plugin.settings_schema().sections {
            for item in section.items {
                if !matches!(item.kind, SettingKind::Button { .. }) {
                    assert!(plugin.get_setting(&item.key).is_some(), "{}", item.key);
                }
            }
        }
        plugin
            .set_setting("smoothing_frames", json!(1_000))
            .unwrap();
        assert_eq!(plugin.get_setting("smoothing_frames"), Some(json!(64)));
        assert!(plugin.set_setting("min_events", json!("many")).is_err());
    }
}
