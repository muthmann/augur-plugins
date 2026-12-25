use std::collections::BTreeSet;

use augur_plugin_api::{
    CameraConfigurationSnapshotV1, CameraDigitalFilterV1, CameraExternalTriggerV1,
    CameraGlobalSettingsV1, CameraParameterValueV1, CameraStreamFormatV1, RoiV1,
};
use neuromorphic_drivers::{Configuration, Location};
use serde_json::{json, Value};

use super::*;
use crate::{catalog::Model, config};

/// What the host sends for a camera with untouched settings.
pub fn snapshot(model: Model) -> CameraConfigurationSnapshotV1 {
    let capabilities = model.capabilities();
    let (width, height) = model.size();
    CameraConfigurationSnapshotV1 {
        schema_version: 1,
        driver_id: None,
        biases: capabilities
            .parameters
            .biases
            .iter()
            .map(|spec| (spec.key.clone(), spec.default_offset))
            .collect(),
        roi: RoiV1 {
            x: 0,
            y: 0,
            width,
            height,
        },
        masked_pixels: Vec::new(),
        digital_filter: CameraDigitalFilterV1 {
            stc_enabled: false,
            stc_threshold_us: 1_000,
            trail_enabled: false,
            erc_enabled: Some(false),
        },
        external_trigger: CameraExternalTriggerV1::default(),
        parameters: capabilities
            .extra_parameters
            .iter()
            .map(|spec| (spec.key.clone(), spec.default_value()))
            .collect(),
        global: CameraGlobalSettingsV1 {
            nm_per_pixel: 1_000.0,
            pixel_scale_calibrated: false,
            sensor_width: width,
            sensor_height: height,
            acq_time_ms: 50,
            event_store_budget_mib: 100,
            preview_interval_ms: 33,
            point_cloud_interval_ms: 67,
            disk_writer_buffer_mib: 4,
            record_sensor_telemetry: false,
        },
    }
}

/// The driver's configuration in its serialized form, which shows all fields.
fn built(model: Model, snapshot: &CameraConfigurationSnapshotV1) -> Value {
    serde_json::to_value(config::build(model, snapshot).unwrap()).unwrap()["configuration"].take()
}

#[test]
fn untouched_settings_are_the_defaults_of_the_driver() {
    use neuromorphic_drivers::{
        centuryarks_vga, inivation_davis346, inivation_dvxplorer, lucid_triton,
        prophesee_evk1_gen4, prophesee_evk3_hd, prophesee_evk4,
    };
    for model in Model::ALL {
        let mut expected = match model {
            Model::Imx636 => serde_json::to_value(prophesee_evk4::DEFAULT_CONFIGURATION),
            Model::Evk3Hd => serde_json::to_value(prophesee_evk3_hd::DEFAULT_CONFIGURATION),
            Model::Evk1Gen4 => serde_json::to_value(prophesee_evk1_gen4::DEFAULT_CONFIGURATION),
            Model::CenturyArksVga => serde_json::to_value(centuryarks_vga::DEFAULT_CONFIGURATION),
            Model::LucidTriton => serde_json::to_value(lucid_triton::DEFAULT_CONFIGURATION),
            Model::DvXplorer => serde_json::to_value(inivation_dvxplorer::DEFAULT_CONFIGURATION),
            Model::Davis346 => serde_json::to_value(inivation_davis346::DEFAULT_CONFIGURATION),
        }
        .unwrap();
        // Nothing may discard events, or record triggers, unless it is asked to.
        match model {
            Model::Imx636 => expected["enable_external_trigger"] = json!(false),
            Model::Davis346 => {
                expected["activity_filter"]["mask_isolated_enable"] = json!(false);
            }
            _ => {}
        }
        assert_eq!(built(model, &snapshot(model)), expected, "{model:?}");
    }
}

#[test]
fn every_declared_setting_reaches_the_driver() {
    for model in Model::ALL {
        let default = snapshot(model);
        let before = built(model, &default);
        let capabilities = model.capabilities();
        for spec in &capabilities.parameters.biases {
            for value in [spec.min, spec.max] {
                let mut changed = default.clone();
                changed.biases.insert(spec.key.clone(), value);
                if value != spec.default_offset {
                    assert_ne!(built(model, &changed), before, "{model:?} {}", spec.key);
                }
            }
            let mut invalid = default.clone();
            invalid.biases.insert(spec.key.clone(), spec.max + 1);
            assert!(
                config::build(model, &invalid).is_err(),
                "{model:?} {}",
                spec.key
            );
        }
        for spec in &capabilities.extra_parameters {
            let mut changed = default.clone();
            let value = match spec.default_value() {
                CameraParameterValueV1::Switch(value) => CameraParameterValueV1::Switch(!value),
                CameraParameterValueV1::Integer(value) => {
                    CameraParameterValueV1::Integer(value + 1)
                }
                CameraParameterValueV1::Choice(_) => {
                    CameraParameterValueV1::Choice(match &spec.kind {
                        augur_plugin_api::CameraParameterKindV1::Choice { options, .. } => {
                            options[1].value.clone()
                        }
                        _ => unreachable!(),
                    })
                }
            };
            changed.parameters.insert(spec.key.clone(), value);
            if spec.key == catalog::RATE_LIMIT_MEV_S {
                // Has an effect only while the limit is on.
                changed.parameters.insert(
                    catalog::RATE_LIMIT.into(),
                    CameraParameterValueV1::Switch(true),
                );
            }
            assert_ne!(built(model, &changed), before, "{model:?} {}", spec.key);
        }
    }
}

#[test]
fn setting_keys_are_unique_and_unknown_ones_are_ignored() {
    for model in Model::ALL {
        let capabilities = model.capabilities();
        let keys: Vec<_> = capabilities
            .parameters
            .biases
            .iter()
            .map(|spec| &spec.key)
            .chain(capabilities.extra_parameters.iter().map(|spec| &spec.key))
            .collect();
        assert_eq!(keys.iter().collect::<BTreeSet<_>>().len(), keys.len());

        let mut other = snapshot(model);
        other.biases.insert("bias_of_another_camera".into(), 9_999);
        assert_eq!(built(model, &other), built(model, &snapshot(model)));
    }
}

fn is_set(mask: &Value, bit: usize) -> bool {
    (mask[bit / 64].as_u64().unwrap() >> (bit % 64)) & 1 == 1
}

#[test]
fn the_region_of_interest_masks_everything_outside() {
    for (model, reversed) in [
        (Model::Imx636, true),
        (Model::Evk3Hd, true),
        (Model::LucidTriton, false),
    ] {
        let mut snapshot = snapshot(model);
        snapshot.roi = RoiV1 {
            x: 100,
            y: 10,
            width: 64,
            height: 20,
        };
        let configuration = built(model, &snapshot);
        assert_eq!(configuration["mask_intersection_only"], json!(false));
        for x in 0..1280 {
            let masked = !(100..164).contains(&x);
            assert_eq!(is_set(&configuration["x_mask"], x), masked, "x = {x}");
        }
        for y in 0..720 {
            let masked = !(10..30).contains(&y);
            let bit = if reversed { 719 - y } else { y };
            assert_eq!(is_set(&configuration["y_mask"], bit), masked, "y = {y}");
        }
    }
}

#[test]
fn a_region_of_interest_is_refused_where_the_driver_has_none() {
    for model in Model::ALL {
        let mut cropped = snapshot(model);
        cropped.roi.width -= 2;
        assert_eq!(
            config::build(model, &cropped).is_ok(),
            model.capabilities().supports_roi,
            "{model:?}"
        );
        let mut too_large = snapshot(model);
        too_large.roi.x = 1;
        assert!(config::build(model, &too_large).is_err());
    }
}

#[test]
fn masked_pixels_fill_all_64_slots() {
    let mut snapshot = snapshot(Model::Imx636);
    snapshot.masked_pixels = (0..64).map(|i| (1279 - i, 11 * i)).collect();
    let mask = &built(Model::Imx636, &snapshot)["pixel_mask"];
    for (slot, &(x, y)) in snapshot.masked_pixels.iter().enumerate() {
        // The way the driver reads a slot and converts it for the sensor.
        let code = if slot < 63 {
            (mask[slot / 3].as_u64().unwrap() >> ((slot % 3) * 21)) & 0x1F_FFFF
        } else {
            (0..21).fold(0, |code, bit| {
                code | ((mask[bit].as_u64().unwrap() >> 63) << bit)
            })
        };
        assert_eq!((code - 1) % 1280, u64::from(x));
        assert_eq!(719 - (code - 1) / 1280, u64::from(y));
    }
    snapshot.masked_pixels.push((0, 0));
    assert!(config::build(Model::Imx636, &snapshot).is_err());
}

#[test]
fn rate_limits_count_events_per_period() {
    let mut snapshot = snapshot(Model::Imx636);
    snapshot.parameters.insert(
        catalog::RATE_LIMIT.into(),
        CameraParameterValueV1::Switch(true),
    );
    snapshot.parameters.insert(
        catalog::RATE_LIMIT_MEV_S.into(),
        CameraParameterValueV1::Integer(1_000),
    );
    let limiter = &built(Model::Imx636, &snapshot)["rate_limiter"];
    let period = limiter["reference_period_us"].as_u64().unwrap();
    let events = limiter["maximum_events_per_period"].as_u64().unwrap();
    assert_eq!(events / period, 1_000);
    // Widths of the sensor's register fields.
    assert!(period < 1 << 10 && events < 1 << 22);
}

#[test]
fn settings_written_only_at_the_start_are_recognized() {
    let restart = |model: Model, change: &dyn Fn(&mut CameraConfigurationSnapshotV1)| {
        let mut changed = snapshot(model);
        change(&mut changed);
        let build = |snapshot| -> Configuration { config::build(model, snapshot).unwrap() };
        config::needs_restart(&build(&snapshot(model)), &build(&changed)).is_some()
    };
    let limit = |snapshot: &mut CameraConfigurationSnapshotV1| {
        snapshot.parameters.insert(
            catalog::RATE_LIMIT.into(),
            CameraParameterValueV1::Switch(true),
        );
    };
    assert!(restart(Model::Imx636, &limit));
    assert!(restart(Model::Evk3Hd, &limit));
    assert!(!restart(Model::LucidTriton, &limit));
    assert!(restart(Model::Imx636, &|s| s.external_trigger.enabled = true));
    assert!(restart(Model::DvXplorer, &|s| {
        s.biases.insert("on".into(), 3);
    }));
    assert!(!restart(Model::Davis346, &|s| {
        s.biases.insert("onbn".into(), 3);
    }));
    for model in Model::ALL {
        assert!(!restart(model, &|s| s.masked_pixels.clear()), "{model:?}");
    }
}

#[test]
fn only_inivation_cameras_are_decoded() {
    for model in Model::ALL {
        let format = model.capabilities().stream_format;
        assert_eq!(
            format == CameraStreamFormatV1::Decoded,
            model.vendor() == "iniVation",
            "{model:?}"
        );
    }
}

#[test]
fn a_camera_without_access_is_listed_but_not_opened() {
    let camera = Found {
        id: "usb:001:002".into(),
        model: Model::Davis346,
        product: None,
        serial: None,
        location: Location::BusNumberAndAddress {
            bus_number: 1,
            address: 2,
        },
        problem: Some("in use".into()),
    };
    assert_eq!(status(&camera), "in use");
    let ready = Found {
        problem: None,
        ..camera.clone()
    };
    assert!(status(&ready).contains("beta"));
    let device = device(camera);
    assert_eq!(device.info.model, "DAVIS346");
    assert_eq!(device.capabilities.unwrap().width, 346);
}

#[test]
fn the_network_is_searched_only_on_request() {
    let mut plugin = EventCamerasPlugin::default();
    assert_eq!(plugin.get_setting(NETWORK_SETTING), Some(json!(false)));
    plugin.set_setting(NETWORK_SETTING, json!(true)).unwrap();
    assert_eq!(plugin.get_setting(NETWORK_SETTING), Some(json!(true)));
    assert!(plugin.set_setting(NETWORK_SETTING, json!("yes")).is_err());
}

#[test]
fn an_unknown_camera_is_not_opened() {
    let mut plugin = EventCamerasPlugin::default();
    let error = plugin.open_source("missing").err().unwrap();
    assert!(error.contains("no longer connected"), "{error}");
}
