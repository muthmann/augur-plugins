//! The supported camera models and the settings each one offers.
//!
//! Only settings that `neuromorphic-drivers` really writes to the camera are
//! listed. A control without an effect would be worse than a missing one.

use augur_plugin_api::{
    BiasParameterSpecV1, CameraParameterKindV1, CameraParameterOptionV1, CameraParameterSchemaV1,
    CameraParameterSpecV1, CameraSourceCapabilitiesV1, CameraStreamFormatV1,
    PixelMaskCapabilitiesV1, SensorMonitoringCapabilitiesV1, TriggerChannelSpecV1,
};
use neuromorphic_drivers::{
    centuryarks_vga, inivation_davis346, inivation_dvxplorer, prophesee_evk1_gen4,
    prophesee_evk3_hd,
};

pub const RATE_LIMIT: &str = "rate_limit";
pub const RATE_LIMIT_MEV_S: &str = "rate_limit_mev_s";
pub const CLOCK: &str = "clock";
pub const NRST: &str = "nrst";
pub const LOG: &str = "log";
pub const LOG_A: &str = "log_a";
pub const NOISE_FILTER: &str = "noise_filter";
pub const NOISE_FILTER_STEPS: &str = "noise_filter_steps";
pub const REFRACTORY_FILTER: &str = "refractory_filter";
pub const REFRACTORY_FILTER_STEPS: &str = "refractory_filter_steps";
pub const POLARITY: &str = "polarity";

/// The sensor has 64 slots for single masked pixels.
pub const IMX636_MASK_SLOTS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    /// EVK4-compatible cameras with an IMX636 that AugurRS does not know
    /// itself: SilkyEvCam HD and IDS uEye EVS. The EVK4 is left to AugurRS.
    Imx636,
    Evk3Hd,
    Evk1Gen4,
    CenturyArksVga,
    LucidTriton,
    DvXplorer,
    Davis346,
}

impl Model {
    #[cfg(test)]
    pub const ALL: [Self; 7] = [
        Self::Imx636,
        Self::Evk3Hd,
        Self::Evk1Gen4,
        Self::CenturyArksVga,
        Self::LucidTriton,
        Self::DvXplorer,
        Self::Davis346,
    ];

    pub fn vendor(self) -> &'static str {
        match self {
            Self::Imx636 => "CenturyArks / IDS",
            Self::Evk3Hd | Self::Evk1Gen4 => "Prophesee",
            Self::CenturyArksVga => "CenturyArks",
            Self::LucidTriton => "Lucid",
            Self::DvXplorer | Self::Davis346 => "iniVation",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Imx636 => "IMX636 camera",
            Self::Evk3Hd => "EVK3 HD",
            Self::Evk1Gen4 => "EVK1 Gen4",
            Self::CenturyArksVga => "SilkyEvCam VGA",
            Self::LucidTriton => "Triton EVS",
            Self::DvXplorer => "DVXplorer",
            Self::Davis346 => "DAVIS346",
        }
    }

    /// Whether preview, settings and recording were checked with a real camera.
    /// Until then the model is in beta. Keep the table in the README in step.
    pub fn tested(self) -> bool {
        match self {
            Self::Imx636
            | Self::Evk3Hd
            | Self::Evk1Gen4
            | Self::CenturyArksVga
            | Self::LucidTriton
            | Self::DvXplorer
            | Self::Davis346 => false,
        }
    }

    pub fn size(self) -> (u16, u16) {
        match self {
            Self::Imx636 | Self::Evk3Hd | Self::Evk1Gen4 | Self::LucidTriton => (1280, 720),
            Self::CenturyArksVga | Self::DvXplorer => (640, 480),
            Self::Davis346 => (346, 260),
        }
    }

    pub fn is_decoded(self) -> bool {
        matches!(self, Self::DvXplorer | Self::Davis346)
    }

    fn pixel_pitch_nm(self) -> f64 {
        match self {
            Self::Imx636 | Self::Evk3Hd | Self::Evk1Gen4 | Self::LucidTriton => 4_860.0,
            Self::CenturyArksVga => 15_000.0,
            Self::DvXplorer => 9_000.0,
            Self::Davis346 => 18_500.0,
        }
    }

    pub fn capabilities(self) -> CameraSourceCapabilitiesV1 {
        let (width, height) = self.size();
        CameraSourceCapabilitiesV1 {
            default_pixel_pitch_nm: Some(self.pixel_pitch_nm()),
            supports_roi: !matches!(self, Self::Evk1Gen4 | Self::CenturyArksVga),
            pixel_mask: self.pixel_mask(),
            trigger_channels: match self {
                Self::Imx636 => vec![TriggerChannelSpecV1 {
                    channel: 0,
                    label: "Record edges on the trigger input".into(),
                    description: "Adds external trigger edges to the event stream, timed by the \
                                  camera clock. Applied when the camera starts."
                        .into(),
                }],
                _ => Vec::new(),
            },
            monitoring: SensorMonitoringCapabilitiesV1 {
                illumination: self == Self::Imx636,
                temperature: matches!(self, Self::Imx636 | Self::LucidTriton),
                ..Default::default()
            },
            parameters: CameraParameterSchemaV1 {
                biases_summary: self.biases_summary().into(),
                biases: self.biases(),
                ..Default::default()
            },
            stream_format: if self.is_decoded() {
                CameraStreamFormatV1::Decoded
            } else {
                CameraStreamFormatV1::Evt3
            },
            extra_parameters: self.parameters(),
            ..CameraSourceCapabilitiesV1::generic_unknown(width, height)
        }
    }

    fn pixel_mask(self) -> PixelMaskCapabilitiesV1 {
        match self {
            Self::Imx636 => PixelMaskCapabilitiesV1 {
                supported: true,
                max_slots: Some(IMX636_MASK_SLOTS),
                label: "Pixel Mask".into(),
                description: "Switches off up to 64 single pixels in the camera.".into(),
            },
            Self::DvXplorer | Self::Davis346 => PixelMaskCapabilitiesV1 {
                supported: true,
                max_slots: None,
                label: "Pixel Mask".into(),
                description: "Discards events of single pixels on the computer, before preview \
                              and recording. The camera still sends them."
                    .into(),
            },
            _ => PixelMaskCapabilitiesV1::default(),
        }
    }

    fn biases_summary(self) -> &'static str {
        match self {
            Self::Imx636 | Self::LucidTriton => {
                "Offsets from the factory setting of this camera. 0 keeps the factory setting."
            }
            Self::Evk3Hd | Self::Evk1Gen4 | Self::CenturyArksVga => {
                "Register values as the camera uses them, without a physical unit."
            }
            Self::DvXplorer => {
                "Levels without a physical unit. Applied when the camera starts: restart the \
                 preview after a change."
            }
            Self::Davis346 => {
                "Bias currents as positions on the camera's coarse/fine scale, from 0 (lowest) \
                 to 2040 (highest)."
            }
        }
    }

    fn biases(self) -> Vec<BiasParameterSpecV1> {
        match self {
            Self::Imx636 => imx636_biases(false),
            Self::LucidTriton => imx636_biases(true),
            Self::Evk3Hd => {
                let defaults = prophesee_evk3_hd::DEFAULT_CONFIGURATION.biases;
                register_biases(
                    &[
                        ("diff_on", defaults.diff_on.into(), ON),
                        ("diff_off", defaults.diff_off.into(), OFF),
                        ("diff", defaults.diff.into(), REFERENCE),
                        ("fo_p", defaults.fo_p.into(), LOW_PASS),
                        ("fo_n", defaults.fo_n.into(), LOW_PASS),
                        ("hpf", defaults.hpf.into(), HIGH_PASS),
                        ("refr", defaults.refr.into(), REFRACTORY),
                        ("pr", defaults.pr.into(), PHOTORECEPTOR),
                        ("reqpuy", defaults.reqpuy.into(), READOUT),
                        ("blk", defaults.blk.into(), READOUT),
                    ],
                    255,
                )
            }
            Self::Evk1Gen4 => {
                let defaults = prophesee_evk1_gen4::DEFAULT_CONFIGURATION.biases;
                register_biases(
                    &[
                        ("diff_on", defaults.diff_on.into(), ON),
                        ("diff_off", defaults.diff_off.into(), OFF),
                        ("diff", defaults.diff.into(), REFERENCE),
                        ("fo_n", defaults.fo_n.into(), LOW_PASS),
                        ("hpf", defaults.hpf.into(), HIGH_PASS),
                        ("refr", defaults.refr.into(), REFRACTORY),
                        ("pr", defaults.pr.into(), PHOTORECEPTOR),
                    ],
                    255,
                )
            }
            Self::CenturyArksVga => {
                let defaults = centuryarks_vga::DEFAULT_CONFIGURATION.biases;
                // The value field is 12 bits wide. Larger values would spill
                // into the control bits of the register.
                register_biases(
                    &[
                        ("diff_on", defaults.diff_on.into(), ON),
                        ("diff_off", defaults.diff_off.into(), OFF),
                        ("diff", defaults.diff.into(), REFERENCE),
                        ("fo", defaults.fo.into(), LOW_PASS),
                        ("hpf", defaults.hpf.into(), HIGH_PASS),
                        ("refr", defaults.refr.into(), REFRACTORY),
                        ("pr", defaults.pr.into(), PHOTORECEPTOR),
                    ],
                    4_095,
                )
            }
            Self::DvXplorer => {
                let defaults = inivation_dvxplorer::DEFAULT_CONFIGURATION.biases;
                // `amp` is missing and `on`/`off` end at 8 because the driver
                // writes the same value for everything beyond that.
                vec![
                    bias("on", ON, 0, 8, defaults.on.into()),
                    bias("off", OFF, 0, 8, defaults.off.into()),
                    bias("sf", "Source follower level.", 0, 3, defaults.sf.into()),
                    bias(
                        "log_d",
                        "Logarithmic amplifier level.",
                        0,
                        2,
                        defaults.log_d.into(),
                    ),
                ]
            }
            Self::Davis346 => {
                let d = inivation_davis346::DEFAULT_CONFIGURATION.biases;
                register_biases(
                    &[
                        ("onbn", d.onbn.into(), ON),
                        ("offbn", d.offbn.into(), OFF),
                        ("diffbn", d.diffbn.into(), REFERENCE),
                        ("prbp", d.prbp.into(), PHOTORECEPTOR),
                        ("prsfbp", d.prsfbp.into(), "Photoreceptor source follower."),
                        ("refrbp", d.refrbp.into(), REFRACTORY),
                        ("localbufbn", d.localbufbn.into(), READOUT),
                        ("padfollbn", d.padfollbn.into(), READOUT),
                        ("pixinvbn", d.pixinvbn.into(), READOUT),
                        ("readoutbufbp", d.readoutbufbp.into(), READOUT),
                        ("apsrosfbn", d.apsrosfbn.into(), READOUT),
                        ("adccompbp", d.adccompbp.into(), READOUT),
                        ("colsellowbn", d.colsellowbn.into(), READOUT),
                        ("dacbufbp", d.dacbufbp.into(), READOUT),
                        ("lcoltimeoutbn", d.lcoltimeoutbn.into(), READOUT),
                        ("aepdbn", d.aepdbn.into(), READOUT),
                        ("aepuxbp", d.aepuxbp.into(), READOUT),
                        ("aepuybp", d.aepuybp.into(), READOUT),
                        ("ifrefrbn", d.ifrefrbn.into(), READOUT),
                        ("ifthrbn", d.ifthrbn.into(), READOUT),
                        ("biasbuffer", d.biasbuffer.into(), READOUT),
                    ],
                    2_040,
                )
            }
        }
    }

    fn parameters(self) -> Vec<CameraParameterSpecV1> {
        match self {
            Self::Imx636 => {
                let mut specs = rate_limit(true);
                specs.push(choice(
                    CLOCK,
                    "Clock",
                    "Shares one clock between several cameras. Applied when the camera starts.",
                    &[
                        ("internal", "Internal"),
                        ("internal_output", "Internal, with clock output"),
                        ("external", "External"),
                    ],
                ));
                specs
            }
            Self::Evk3Hd => rate_limit(true),
            Self::LucidTriton => rate_limit(false),
            Self::DvXplorer => {
                let defaults = inivation_dvxplorer::DEFAULT_CONFIGURATION.biases;
                let at_start = "Sensor switch. Applied when the camera starts.";
                vec![
                    switch(NRST, "Bias nrst", at_start, defaults.nrst),
                    switch(LOG, "Bias log", at_start, defaults.log),
                    switch(LOG_A, "Bias log_a", at_start, defaults.log_a),
                ]
            }
            Self::Davis346 => vec![
                switch(
                    NOISE_FILTER,
                    "Background noise filter",
                    "The camera discards events without a recent neighbour.",
                    false,
                ),
                integer(
                    NOISE_FILTER_STEPS,
                    "Noise filter window (250 µs steps)",
                    "How recent a neighbouring event must be. 8 steps are 2 ms.",
                    (1, 400, 8),
                    None,
                ),
                switch(
                    REFRACTORY_FILTER,
                    "Refractory filter",
                    "The camera discards events that follow too soon at the same pixel.",
                    false,
                ),
                integer(
                    REFRACTORY_FILTER_STEPS,
                    "Refractory time (250 µs steps)",
                    "Minimum time between two events of a pixel. 4 steps are 1 ms.",
                    (1, 400, 1),
                    None,
                ),
                choice(
                    POLARITY,
                    "Polarity",
                    "Which events the camera sends.",
                    &[
                        ("both", "ON and OFF"),
                        ("on", "Only ON"),
                        ("off", "Only OFF"),
                    ],
                ),
            ],
            Self::Evk1Gen4 | Self::CenturyArksVga => Vec::new(),
        }
    }
}

const ON: &str = "Threshold for ON events, which report rising brightness.";
const OFF: &str = "Threshold for OFF events, which report falling brightness.";
const REFERENCE: &str = "Reference level of both event thresholds. Rarely needs a change.";
const LOW_PASS: &str = "Low-pass filter of the pixel. Limits its response to fast flicker.";
const HIGH_PASS: &str = "High-pass filter of the pixel. Suppresses slow brightness changes.";
const REFRACTORY: &str = "Dead time of a pixel after an event.";
const PHOTORECEPTOR: &str = "Speed of the photoreceptor. Rarely needs a change.";
const READOUT: &str = "Internal circuit of the sensor. Keep the default unless you know why.";

fn bias(key: &str, description: &str, min: i32, max: i32, default: i32) -> BiasParameterSpecV1 {
    BiasParameterSpecV1 {
        key: key.into(),
        label: key.into(),
        description: description.into(),
        min,
        max,
        default_offset: default,
        monitored_quantity: None,
    }
}

fn register_biases(entries: &[(&str, i32, &str)], max: i32) -> Vec<BiasParameterSpecV1> {
    entries
        .iter()
        .map(|&(key, default, description)| bias(key, description, 0, max, default))
        .collect()
}

/// Same names and ranges as for the EVK4 in AugurRS, which has this sensor.
fn imx636_biases(with_reference: bool) -> Vec<BiasParameterSpecV1> {
    let mut biases = vec![
        bias("diff_on", ON, -85, 140, 0),
        bias("diff_off", OFF, -35, 190, 0),
        bias("fo", LOW_PASS, -35, 55, 0),
        bias("hpf", HIGH_PASS, 0, 120, 0),
        bias("refr", REFRACTORY, -20, 235, 0),
    ];
    if with_reference {
        biases.push(bias("diff", REFERENCE, -25, 23, 0));
    }
    biases
}

fn rate_limit(at_start: bool) -> Vec<CameraParameterSpecV1> {
    let note = if at_start {
        " Applied when the camera starts."
    } else {
        ""
    };
    vec![
        switch(
            RATE_LIMIT,
            "Limit event rate",
            &format!("The camera discards events above the limit below.{note}"),
            false,
        ),
        integer(
            RATE_LIMIT_MEV_S,
            "Event rate limit",
            &format!("Million events per second.{note}"),
            (1, 1_000, 100),
            Some("Mev/s"),
        ),
    ]
}

fn spec(
    key: &str,
    label: &str,
    description: &str,
    kind: CameraParameterKindV1,
) -> CameraParameterSpecV1 {
    CameraParameterSpecV1 {
        key: key.into(),
        label: label.into(),
        description: description.into(),
        kind,
    }
}

fn switch(key: &str, label: &str, description: &str, default: bool) -> CameraParameterSpecV1 {
    spec(
        key,
        label,
        description,
        CameraParameterKindV1::Switch { default },
    )
}

fn integer(
    key: &str,
    label: &str,
    description: &str,
    (min, max, default): (i64, i64, i64),
    unit: Option<&str>,
) -> CameraParameterSpecV1 {
    spec(
        key,
        label,
        description,
        CameraParameterKindV1::Integer {
            min,
            max,
            default,
            unit: unit.map(str::to_owned),
        },
    )
}

/// The first option is the default.
fn choice(
    key: &str,
    label: &str,
    description: &str,
    options: &[(&str, &str)],
) -> CameraParameterSpecV1 {
    spec(
        key,
        label,
        description,
        CameraParameterKindV1::Choice {
            options: options
                .iter()
                .map(|&(value, label)| CameraParameterOptionV1 {
                    value: value.into(),
                    label: label.into(),
                })
                .collect(),
            default: options[0].0.into(),
        },
    )
}
