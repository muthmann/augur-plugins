//! Translates AugurRS settings into the driver's configuration.

use augur_plugin_api::{
    CameraConfigurationSnapshotV1, CameraParameterKindV1, CameraParameterValueV1, RoiV1,
};
use neuromorphic_drivers::{
    centuryarks_vga, devices::BiasesBounds, inivation_davis346, inivation_dvxplorer, lucid_triton,
    prophesee_evk1_gen4, prophesee_evk3_hd, prophesee_evk4, Configuration,
};
use serde_json::json;

use crate::catalog::{self, Model};

/// Period over which IMX636 and Gen4.1 sensors count events for the limit.
const RATE_PERIOD_US: u16 = 200;

/// Reads settings by key, with the declared default for a missing one.
struct Settings<'a> {
    snapshot: &'a CameraConfigurationSnapshotV1,
    capabilities: augur_plugin_api::CameraSourceCapabilitiesV1,
}

impl Settings<'_> {
    fn bias<T: TryFrom<i32>>(&self, key: &str) -> Result<T, String> {
        let spec = self
            .capabilities
            .parameters
            .biases
            .iter()
            .find(|spec| spec.key == key)
            .ok_or_else(|| format!("this camera has no bias '{key}'"))?;
        let value = self
            .snapshot
            .biases
            .get(key)
            .copied()
            .unwrap_or(spec.default_offset);
        if !(spec.min..=spec.max).contains(&value) {
            return Err(format!(
                "bias {key} = {value} is outside {} to {}",
                spec.min, spec.max
            ));
        }
        T::try_from(value).map_err(|_| format!("bias {key} = {value} does not fit"))
    }

    fn value(&self, key: &str) -> Result<CameraParameterValueV1, String> {
        let spec = self
            .capabilities
            .extra_parameters
            .iter()
            .find(|spec| spec.key == key)
            .ok_or_else(|| format!("this camera has no setting '{key}'"))?;
        let value = match self.snapshot.parameters.get(key) {
            Some(value) => value.clone(),
            None => spec.default_value(),
        };
        let valid = match (&spec.kind, &value) {
            (CameraParameterKindV1::Switch { .. }, CameraParameterValueV1::Switch(_)) => true,
            (
                CameraParameterKindV1::Integer { min, max, .. },
                CameraParameterValueV1::Integer(value),
            ) => (min..=max).contains(&value),
            (
                CameraParameterKindV1::Choice { options, .. },
                CameraParameterValueV1::Choice(value),
            ) => options.iter().any(|option| option.value == *value),
            _ => false,
        };
        if valid {
            Ok(value)
        } else {
            Err(format!("{}: {value:?} is not allowed", spec.label))
        }
    }

    fn switch(&self, key: &str) -> Result<bool, String> {
        Ok(self.value(key)? == CameraParameterValueV1::Switch(true))
    }

    fn integer(&self, key: &str) -> Result<i64, String> {
        match self.value(key)? {
            CameraParameterValueV1::Integer(value) => Ok(value),
            _ => Err(format!("setting '{key}' is not a number")),
        }
    }

    fn choice(&self, key: &str) -> Result<String, String> {
        match self.value(key)? {
            CameraParameterValueV1::Choice(value) => Ok(value),
            _ => Err(format!("setting '{key}' is not a choice")),
        }
    }

    /// Limit in million events per second, if switched on.
    fn rate_limit(&self) -> Result<Option<u32>, String> {
        let limit = self.integer(catalog::RATE_LIMIT_MEV_S)? as u32;
        Ok(self.switch(catalog::RATE_LIMIT)?.then_some(limit))
    }
}

pub fn build(
    model: Model,
    snapshot: &CameraConfigurationSnapshotV1,
) -> Result<Configuration, String> {
    let settings = Settings {
        snapshot,
        capabilities: model.capabilities(),
    };
    let roi = checked_roi(model, &snapshot.roi)?;
    Ok(match model {
        Model::Imx636 => Configuration::PropheseeEvk4(prophesee_evk4::Configuration {
            biases: prophesee_evk4::Biases {
                diff_on: settings.bias("diff_on")?,
                diff_off: settings.bias("diff_off")?,
                fo: settings.bias("fo")?,
                hpf: settings.bias("hpf")?,
                refr: settings.bias("refr")?,
                ..prophesee_evk4::DEFAULT_CONFIGURATION.biases
            },
            x_mask: outside(roi.x, roi.width, 1280, false),
            y_mask: outside(roi.y, roi.height, 720, true),
            pixel_mask: imx636_pixel_mask(&snapshot.masked_pixels)?,
            mask_intersection_only: false,
            enable_external_trigger: snapshot.external_trigger.enabled,
            clock: match settings.choice(catalog::CLOCK)?.as_str() {
                "internal_output" => prophesee_evk4::Clock::InternalWithOutputEnabled,
                "external" => prophesee_evk4::Clock::External,
                _ => prophesee_evk4::Clock::Internal,
            },
            rate_limiter: settings
                .rate_limit()?
                .map(|limit| prophesee_evk4::RateLimiter {
                    reference_period_us: RATE_PERIOD_US,
                    maximum_events_per_period: limit * u32::from(RATE_PERIOD_US),
                }),
            enable_output: true,
        }),
        Model::Evk3Hd => Configuration::PropheseeEvk3Hd(prophesee_evk3_hd::Configuration {
            biases: prophesee_evk3_hd::Biases {
                pr: settings.bias("pr")?,
                fo_p: settings.bias("fo_p")?,
                fo_n: settings.bias("fo_n")?,
                hpf: settings.bias("hpf")?,
                diff_on: settings.bias("diff_on")?,
                diff: settings.bias("diff")?,
                diff_off: settings.bias("diff_off")?,
                refr: settings.bias("refr")?,
                reqpuy: settings.bias("reqpuy")?,
                blk: settings.bias("blk")?,
            },
            x_mask: outside(roi.x, roi.width, 1280, false),
            y_mask: outside(roi.y, roi.height, 720, true),
            mask_intersection_only: false,
            rate_limiter: settings
                .rate_limit()?
                .map(|limit| prophesee_evk3_hd::RateLimiter {
                    reference_period_us: RATE_PERIOD_US,
                    maximum_events_per_period: limit * u32::from(RATE_PERIOD_US),
                }),
        }),
        Model::Evk1Gen4 => Configuration::PropheseeEvk1Gen4(prophesee_evk1_gen4::Configuration {
            biases: prophesee_evk1_gen4::Biases {
                pr: settings.bias("pr")?,
                fo_n: settings.bias("fo_n")?,
                hpf: settings.bias("hpf")?,
                diff_on: settings.bias("diff_on")?,
                diff: settings.bias("diff")?,
                diff_off: settings.bias("diff_off")?,
                refr: settings.bias("refr")?,
            },
        }),
        Model::CenturyArksVga => Configuration::CenturyarksVga(centuryarks_vga::Configuration {
            biases: centuryarks_vga::Biases {
                diff_on: settings.bias("diff_on")?,
                diff: settings.bias("diff")?,
                diff_off: settings.bias("diff_off")?,
                fo: settings.bias("fo")?,
                hpf: settings.bias("hpf")?,
                pr: settings.bias("pr")?,
                refr: settings.bias("refr")?,
            },
            ..centuryarks_vga::DEFAULT_CONFIGURATION
        }),
        Model::LucidTriton => Configuration::LucidTriton(lucid_triton::Configuration {
            biases: lucid_triton::Biases {
                fo: settings.bias("fo")?,
                hpf: settings.bias("hpf")?,
                diff_on: settings.bias("diff_on")?,
                diff: settings.bias("diff")?,
                diff_off: settings.bias("diff_off")?,
                refr: settings.bias("refr")?,
            },
            x_mask: outside(roi.x, roi.width, 1280, false),
            // Unlike for the USB cameras, the driver passes rows on as they are.
            y_mask: outside(roi.y, roi.height, 720, false),
            mask_intersection_only: false,
            rate_limiter: settings
                .rate_limit()?
                .map(|limit| lucid_triton::RateLimiter {
                    rate_mev_per_second: Some(f64::from(limit)),
                    reference_period_us: None,
                    reference_event_count: None,
                }),
            enable_output: true,
        }),
        Model::DvXplorer => {
            let mut configuration = inivation_dvxplorer::DEFAULT_CONFIGURATION;
            configuration.biases = inivation_dvxplorer::Biases {
                on: settings.bias("on")?,
                off: settings.bias("off")?,
                sf: settings.bias("sf")?,
                nrst: settings.switch(catalog::NRST)?,
                log: settings.switch(catalog::LOG)?,
                log_a: settings.switch(catalog::LOG_A)?,
                log_d: settings.bias("log_d")?,
                ..configuration.biases
            };
            Configuration::InivationDvxplorer(configuration)
        }
        Model::Davis346 => Configuration::InivationDavis346(davis346(&settings)?),
    })
}

fn davis346(settings: &Settings<'_>) -> Result<inivation_davis346::Configuration, String> {
    let mut configuration = inivation_davis346::DEFAULT_CONFIGURATION;
    configuration.biases = inivation_davis346::Biases {
        localbufbn: settings.bias("localbufbn")?,
        padfollbn: settings.bias("padfollbn")?,
        diffbn: settings.bias("diffbn")?,
        onbn: settings.bias("onbn")?,
        offbn: settings.bias("offbn")?,
        pixinvbn: settings.bias("pixinvbn")?,
        prbp: settings.bias("prbp")?,
        prsfbp: settings.bias("prsfbp")?,
        refrbp: settings.bias("refrbp")?,
        readoutbufbp: settings.bias("readoutbufbp")?,
        apsrosfbn: settings.bias("apsrosfbn")?,
        adccompbp: settings.bias("adccompbp")?,
        colsellowbn: settings.bias("colsellowbn")?,
        dacbufbp: settings.bias("dacbufbp")?,
        lcoltimeoutbn: settings.bias("lcoltimeoutbn")?,
        aepdbn: settings.bias("aepdbn")?,
        aepuxbp: settings.bias("aepuxbp")?,
        aepuybp: settings.bias("aepuybp")?,
        ifrefrbn: settings.bias("ifrefrbn")?,
        ifthrbn: settings.bias("ifthrbn")?,
        biasbuffer: settings.bias("biasbuffer")?,
    };
    // The fields of this struct are private, its serialized form is not.
    configuration.activity_filter = serde_json::from_value(json!({
        "mask_isolated_enable": settings.switch(catalog::NOISE_FILTER)?,
        "mask_isolated_tau": settings.integer(catalog::NOISE_FILTER_STEPS)?,
        "refractory_period_enable": settings.switch(catalog::REFRACTORY_FILTER)?,
        "refractory_period_tau": settings.integer(catalog::REFRACTORY_FILTER_STEPS)?,
    }))
    .map_err(|error| format!("activity filter: {error}"))?;
    configuration.polarity_filter = match settings.choice(catalog::POLARITY)?.as_str() {
        "on" => inivation_davis346::PolarityFilter::MaskOff,
        "off" => inivation_davis346::PolarityFilter::MaskOn,
        _ => inivation_davis346::PolarityFilter::Disabled,
    };
    Ok(configuration)
}

fn checked_roi(model: Model, roi: &RoiV1) -> Result<RoiV1, String> {
    let (width, height) = model.size();
    let fits = |start: u16, length: u16, size: u16| {
        length > 0 && u32::from(start) + u32::from(length) <= u32::from(size)
    };
    if !fits(roi.x, roi.width, width) || !fits(roi.y, roi.height, height) {
        return Err(format!(
            "the region of interest does not fit the {width} × {height} sensor"
        ));
    }
    let full = roi.width == width && roi.height == height;
    if !full && !model.capabilities().supports_roi {
        return Err("this camera has no region of interest".into());
    }
    Ok(*roi)
}

/// One bit per row or column, set for those outside the region of interest.
///
/// The USB drivers count rows from the bottom of the image, AugurRS counts
/// them from the top like the event stream: `reversed` converts.
fn outside<const WORDS: usize>(start: u16, length: u16, size: u16, reversed: bool) -> [u64; WORDS] {
    let mut mask = [0; WORDS];
    for index in (0..size).filter(|&index| index < start || index >= start + length) {
        let bit = usize::from(if reversed { size - 1 - index } else { index });
        mask[bit / 64] |= 1 << (bit % 64);
    }
    mask
}

/// 64 slots of 21 bits: three per word, the last one spread over the top bits.
/// A slot holds the pixel number plus one, or zero.
fn imx636_pixel_mask(pixels: &[(u16, u16)]) -> Result<[u64; 21], String> {
    if pixels.len() > catalog::IMX636_MASK_SLOTS {
        return Err(format!(
            "this camera can mask {} pixels, {} are selected",
            catalog::IMX636_MASK_SLOTS,
            pixels.len()
        ));
    }
    let mut mask = [0u64; 21];
    for (slot, &(x, y)) in pixels.iter().enumerate() {
        if x >= 1280 || y >= 720 {
            return Err(format!("masked pixel ({x}, {y}) is outside the sensor"));
        }
        let code = 1 + u64::from(x) + u64::from(719 - y) * 1280;
        if slot < 63 {
            mask[slot / 3] |= code << ((slot % 3) * 21);
        } else {
            for (bit, word) in mask.iter_mut().enumerate() {
                *word |= ((code >> bit) & 1) << 63;
            }
        }
    }
    Ok(mask)
}

/// Settings the driver writes only while it opens the camera, if they differ.
pub fn needs_restart(current: &Configuration, next: &Configuration) -> Option<&'static str> {
    match (current, next) {
        (Configuration::PropheseeEvk4(a), Configuration::PropheseeEvk4(b)) => {
            if a.rate_limiter != b.rate_limiter {
                Some("the event rate limit")
            } else if a.enable_external_trigger != b.enable_external_trigger {
                Some("the trigger input")
            } else if a.clock != b.clock {
                Some("the clock")
            } else {
                None
            }
        }
        (Configuration::PropheseeEvk3Hd(a), Configuration::PropheseeEvk3Hd(b)) => {
            (a.rate_limiter != b.rate_limiter).then_some("the event rate limit")
        }
        (Configuration::InivationDvxplorer(a), Configuration::InivationDvxplorer(b)) => {
            (a != b).then_some("the biases")
        }
        _ => None,
    }
}

/// Offsets depend on the factory setting of the camera, so their real range is
/// known only once it is open. The driver would cut off values beyond it.
pub fn check_offsets(configuration: &Configuration, bounds: &BiasesBounds) -> Result<(), String> {
    let entries = match (configuration, bounds) {
        (Configuration::PropheseeEvk4(c), BiasesBounds::PropheseeEvk4(b)) => vec![
            ("diff_on", c.biases.diff_on, b.diff_on),
            ("diff_off", c.biases.diff_off, b.diff_off),
            ("fo", c.biases.fo, b.fo),
            ("hpf", c.biases.hpf, b.hpf),
            ("refr", c.biases.refr, b.refr),
        ],
        (Configuration::LucidTriton(c), BiasesBounds::LucidTriton(b)) => vec![
            ("diff_on", c.biases.diff_on, b.diff_on),
            ("diff_off", c.biases.diff_off, b.diff_off),
            ("diff", c.biases.diff, b.diff),
            ("fo", c.biases.fo, b.fo),
            ("hpf", c.biases.hpf, b.hpf),
            ("refr", c.biases.refr, b.refr),
        ],
        _ => Vec::new(),
    };
    for (key, value, range) in entries {
        if value < range.minimum || value > range.maximum {
            return Err(format!(
                "bias {key} = {value}: this camera accepts {} to {}",
                range.minimum, range.maximum
            ));
        }
    }
    Ok(())
}

/// Pixels whose events are kept. Used for cameras whose region of interest and
/// pixel mask are applied on the computer.
pub struct PixelFilter {
    width: u16,
    keep: Vec<bool>,
}

impl PixelFilter {
    pub fn new(model: Model, snapshot: &CameraConfigurationSnapshotV1) -> Result<Self, String> {
        let (width, height) = model.size();
        let roi = checked_roi(model, &snapshot.roi)?;
        let mut keep = vec![false; usize::from(width) * usize::from(height)];
        for y in roi.y..roi.y + roi.height {
            let row = usize::from(y) * usize::from(width);
            keep[row + usize::from(roi.x)..][..usize::from(roi.width)].fill(true);
        }
        for &(x, y) in &snapshot.masked_pixels {
            if x >= width || y >= height {
                return Err(format!("masked pixel ({x}, {y}) is outside the sensor"));
            }
            keep[usize::from(y) * usize::from(width) + usize::from(x)] = false;
        }
        Ok(Self { width, keep })
    }

    pub fn keeps(&self, x: u16, y: u16) -> bool {
        x < self.width
            && self
                .keep
                .get(usize::from(y) * usize::from(self.width) + usize::from(x))
                .copied()
                .unwrap_or(false)
    }
}
