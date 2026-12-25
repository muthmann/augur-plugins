//! Finds connected cameras on a background thread.
//!
//! Reading a serial number claims the USB device for a moment. That would
//! disturb a camera in use, so every device is asked once, when it appears,
//! and remembered until it is unplugged.

use std::{
    net::Ipv4Addr,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use neuromorphic_drivers::{
    centuryarks_vga, lucid_triton, prophesee_evk1_gen4, prophesee_evk3_hd, prophesee_evk4,
    rusb::{self, UsbContext},
    EthernetDevice, Location, UsbDevice,
};

use crate::catalog::Model;

const USB_PERIOD: Duration = Duration::from_secs(1);
const RETRY_PERIOD: Duration = Duration::from_secs(5);
const NETWORK_PERIOD: Duration = Duration::from_secs(10);
/// A camera that streams may miss a search, so one miss is not a removal.
const NETWORK_MISSES: u32 = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub id: String,
    pub model: Model,
    /// Product name reported by the camera, if any.
    pub product: Option<String>,
    pub serial: Option<String>,
    pub location: Location,
    /// Why the camera cannot be used at the moment.
    pub problem: Option<String>,
}

#[derive(Default)]
struct State {
    found: Vec<Found>,
    network: bool,
    /// Whether a search with the current settings has completed.
    ready: bool,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Starts searching at the first request. The host creates plugin instances
/// that never look for a camera.
#[derive(Default)]
pub struct Scanner {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Scanner {
    /// Cameras connected right now. Only the first call waits for a search, so
    /// that programs asking just once, like `augur devices`, get an answer.
    pub fn devices(&self) -> Vec<Found> {
        {
            let mut thread = self.thread.lock().unwrap_or_else(PoisonError::into_inner);
            if thread.is_none() {
                let shared = self.shared.clone();
                *thread = Some(std::thread::spawn(move || run(&shared)));
            }
        }
        let state = self.shared.lock();
        let limit = Duration::from_secs(if state.network { 5 } else { 2 });
        let (state, _) = self
            .shared
            .changed
            .wait_timeout_while(state, limit, |state| !state.ready && !state.stop)
            .unwrap_or_else(PoisonError::into_inner);
        state.found.clone()
    }

    /// Last search result, without starting a search.
    pub fn known(&self) -> Vec<Found> {
        self.shared.lock().found.clone()
    }

    pub fn network(&self) -> bool {
        self.shared.lock().network
    }

    pub fn set_network(&self, enabled: bool) {
        self.shared.lock().network = enabled;
        self.shared.changed.notify_all();
    }
}

impl Drop for Scanner {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.changed.notify_all();
        let thread = self
            .thread
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(thread) = thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(shared: &Shared) {
    let mut usb = UsbSearch::default();
    let mut network = NetworkSearch::default();
    loop {
        let network_enabled = {
            let state = shared.lock();
            if state.stop {
                return;
            }
            state.network
        };
        let mut found = usb.search();
        found.extend(network.search(network_enabled));
        make_ids_unique(&mut found);

        let mut state = shared.lock();
        state.found = found;
        state.ready = true;
        shared.changed.notify_all();
        let (state, _) = shared
            .changed
            .wait_timeout_while(state, USB_PERIOD, |state| {
                !state.stop && state.network == network_enabled
            })
            .unwrap_or_else(PoisonError::into_inner);
        if state.stop {
            return;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UsbKey {
    bus: u8,
    address: u8,
    ids: (u16, u16),
}

enum Identity {
    Camera(Found),
    /// Not a camera this plugin supports, or one AugurRS supports itself.
    Other,
    Failed {
        /// What to list meanwhile, if the USB IDs leave no doubt.
        camera: Option<Found>,
        at: Instant,
    },
}

#[derive(Default)]
struct UsbSearch {
    context: Option<rusb::Context>,
    known: Vec<(UsbKey, Identity)>,
}

impl UsbSearch {
    fn search(&mut self) -> Vec<Found> {
        if self.context.is_none() {
            self.context = rusb::Context::new().ok();
        }
        let Some(devices) = self
            .context
            .as_ref()
            .and_then(|context| context.devices().ok())
        else {
            return Vec::new();
        };
        let mut seen = Vec::new();
        for device in devices.iter() {
            let Ok(descriptor) = device.device_descriptor() else {
                continue;
            };
            let ids = (descriptor.vendor_id(), descriptor.product_id());
            let candidates = candidates(ids);
            if candidates.is_empty() {
                continue;
            }
            let key = UsbKey {
                bus: device.bus_number(),
                address: device.address(),
                ids,
            };
            seen.push(key);
            let known = self.known.iter().position(|(other, _)| *other == key);
            let ask = match known.map(|index| &self.known[index].1) {
                None => true,
                Some(Identity::Failed { at, .. }) => at.elapsed() >= RETRY_PERIOD,
                Some(_) => false,
            };
            if ask {
                let identity = identify(&device, &descriptor, key, candidates);
                match known {
                    Some(index) => self.known[index].1 = identity,
                    None => self.known.push((key, identity)),
                }
            }
        }
        self.known.retain(|(key, _)| seen.contains(key));
        self.known
            .iter()
            .filter_map(|(_, identity)| match identity {
                Identity::Camera(found) => Some(found.clone()),
                Identity::Failed { camera, .. } => camera.clone(),
                Identity::Other => None,
            })
            .collect()
    }
}

/// Models that use these USB IDs. Several share those of the USB controller.
fn candidates(ids: (u16, u16)) -> &'static [Model] {
    match ids {
        (0x152A, 0x8419) => &[Model::DvXplorer],
        (0x152A, 0x841A) => &[Model::Davis346],
        (0x31F7, 0x0003 | 0x0004) | (0x1409, 0x8E00) => &[Model::Imx636],
        (0x31F7, 0x0002) | (0x03FD, 0x5832) => &[Model::CenturyArksVga],
        (0x04B4, 0x00F4) => &[Model::Evk3Hd, Model::Evk1Gen4],
        (0x04B4, 0x00F5) => &[Model::Evk3Hd],
        _ => &[],
    }
}

/// Whether AugurRS itself, or nobody we know, should handle this product.
fn is_foreign(ids: (u16, u16), product: Option<&str>) -> bool {
    match ids.0 {
        // AugurRS has its own EVK4 driver. Do not touch the camera at all.
        0x04B4 => product.is_some_and(|product| product.starts_with("EVK4")),
        // Prophesee boards with other sensors share this ID.
        0x03FD => !product.is_some_and(|product| product.contains("SilkyEvCam")),
        _ => false,
    }
}

fn identify(
    device: &rusb::Device<rusb::Context>,
    descriptor: &rusb::DeviceDescriptor,
    key: UsbKey,
    candidates: &[Model],
) -> Identity {
    let location = Location::BusNumberAndAddress {
        bus_number: key.bus,
        address: key.address,
    };
    let camera = |model, product: Option<String>, serial: Option<String>, problem| {
        let serial = serial.filter(|serial| !serial.is_empty());
        Found {
            id: serial.clone().unwrap_or_else(|| bus_id(&location)),
            model,
            product,
            serial,
            location,
            problem,
        }
    };
    let failed = |product: Option<String>, error: rusb::Error| Identity::Failed {
        camera: match candidates {
            [model] if key.ids.0 != 0x04B4 && key.ids.0 != 0x03FD => {
                Some(camera(*model, product, None, Some(explain(error))))
            }
            _ => None,
        },
        at: Instant::now(),
    };

    let mut handle = match device.open() {
        Ok(handle) => handle,
        Err(error) => return failed(None, error),
    };
    let text = |index: Option<u8>| {
        index
            .and_then(|index| handle.read_string_descriptor_ascii(index).ok())
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    let product = text(descriptor.product_string_index());
    let usb_serial = text(descriptor.serial_number_string_index());
    if is_foreign(key.ids, product.as_deref()) {
        return Identity::Other;
    }

    let mut last_error = None;
    for &model in candidates {
        let serial = match model {
            // These carry the serial number in the USB descriptor.
            Model::DvXplorer | Model::Davis346 => {
                return Identity::Camera(camera(model, product, usb_serial, None));
            }
            Model::Imx636 => prophesee_evk4::Device::read_serial(&mut handle),
            Model::Evk3Hd => prophesee_evk3_hd::Device::read_serial(&mut handle),
            Model::Evk1Gen4 => prophesee_evk1_gen4::Device::read_serial(&mut handle),
            Model::CenturyArksVga => centuryarks_vga::Device::read_serial(&mut handle),
            Model::LucidTriton => continue,
        };
        match serial {
            Ok(Some(serial)) => {
                return Identity::Camera(camera(model, product, Some(serial), None));
            }
            // The device does not know the question, so it is another one.
            Ok(None) | Err(rusb::Error::Pipe) => {}
            Err(error) => last_error = Some(error),
        }
    }
    match last_error {
        Some(error) => failed(product, error),
        None => Identity::Other,
    }
}

fn explain(error: rusb::Error) -> String {
    match error {
        rusb::Error::Access if cfg!(target_os = "linux") => {
            "no permission for the USB device; install the udev rules from the plugin's README"
                .into()
        }
        rusb::Error::Access | rusb::Error::Busy => "the camera is in use by another program".into(),
        rusb::Error::NotSupported if cfg!(windows) => {
            "no WinUSB driver is installed for the camera".into()
        }
        error => format!("the camera did not answer ({error})"),
    }
}

fn bus_id(location: &Location) -> String {
    match location {
        Location::BusNumberAndAddress {
            bus_number,
            address,
        } => format!("usb:{bus_number:03}:{address:03}"),
        Location::Address(address) => address.to_string(),
    }
}

/// Cameras without a serial number of their own report zeros. Fall back to the
/// connection where an ID would name two cameras.
fn make_ids_unique(found: &mut [Found]) {
    let ids: Vec<String> = found.iter().map(|camera| camera.id.clone()).collect();
    for (camera, id) in found.iter_mut().zip(&ids) {
        if ids.iter().filter(|other| *other == id).count() > 1 {
            camera.id = bus_id(&camera.location);
        }
    }
}

#[derive(Default)]
struct NetworkSearch {
    last: Option<Instant>,
    known: Vec<(Ipv4Addr, Found, u32)>,
}

impl NetworkSearch {
    fn search(&mut self, enabled: bool) -> Vec<Found> {
        if !enabled {
            *self = Self::default();
            return Vec::new();
        }
        if self
            .last
            .is_none_or(|last| last.elapsed() >= NETWORK_PERIOD)
        {
            let answers = <lucid_triton::Device as EthernetDevice>::list_devices()
                .into_iter()
                .filter_map(|device| {
                    let Location::Address(address) = device.location else {
                        return None;
                    };
                    let serial = device.serial.ok().filter(|serial| !serial.is_empty());
                    Some((
                        address,
                        Found {
                            id: serial.clone().unwrap_or_else(|| address.to_string()),
                            model: Model::LucidTriton,
                            product: None,
                            serial,
                            location: device.location,
                            problem: None,
                        },
                    ))
                })
                .collect();
            self.update(answers);
            self.last = Some(Instant::now());
        }
        self.known
            .iter()
            .map(|(_, found, _)| found.clone())
            .collect()
    }

    fn update(&mut self, answers: Vec<(Ipv4Addr, Found)>) {
        for (_, _, misses) in &mut self.known {
            *misses += 1;
        }
        for (address, found) in answers {
            self.known.retain(|(known, _, _)| *known != address);
            self.known.push((address, found, 0));
        }
        self.known.retain(|(_, _, misses)| *misses < NETWORK_MISSES);
        self.known.sort_by_key(|(address, _, _)| *address);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera(id: &str, address: u8) -> Found {
        Found {
            id: id.into(),
            model: Model::DvXplorer,
            product: None,
            serial: Some(id.into()),
            location: Location::BusNumberAndAddress {
                bus_number: 1,
                address,
            },
            problem: None,
        }
    }

    #[test]
    fn the_evk4_is_left_to_augur() {
        assert!(is_foreign((0x04B4, 0x00F5), Some("EVK4")));
        assert!(!is_foreign((0x04B4, 0x00F5), Some("EVK3")));
        assert!(!is_foreign((0x04B4, 0x00F5), None));
        assert!(is_foreign((0x03FD, 0x5832), Some("EVK")));
        assert!(!is_foreign(
            (0x03FD, 0x5832),
            Some("SilkyEvCam Gen3.1 v03.09.00C")
        ));
        assert!(!candidates((0x04B4, 0x00F5)).contains(&Model::Imx636));
    }

    #[test]
    fn every_usb_model_is_found_by_the_ids_of_its_driver() {
        use neuromorphic_drivers::{inivation_davis346, inivation_dvxplorer};
        for (model, ids) in [
            (
                Model::DvXplorer,
                inivation_dvxplorer::Device::VENDOR_AND_PRODUCT_IDS,
            ),
            (
                Model::Davis346,
                inivation_davis346::Device::VENDOR_AND_PRODUCT_IDS,
            ),
            (
                Model::Evk3Hd,
                prophesee_evk3_hd::Device::VENDOR_AND_PRODUCT_IDS,
            ),
            (
                Model::Evk1Gen4,
                prophesee_evk1_gen4::Device::VENDOR_AND_PRODUCT_IDS,
            ),
            (
                Model::CenturyArksVga,
                centuryarks_vga::Device::VENDOR_AND_PRODUCT_IDS,
            ),
            (
                Model::Imx636,
                prophesee_evk4::Device::VENDOR_AND_PRODUCT_IDS,
            ),
        ] {
            for &ids in ids {
                let left_to_augur = model == Model::Imx636 && ids.0 == 0x04B4;
                assert_eq!(
                    candidates(ids).contains(&model),
                    !left_to_augur,
                    "{model:?} {ids:04X?}"
                );
            }
        }
    }

    #[test]
    fn cameras_with_the_same_serial_stay_apart() {
        let mut found = vec![camera("00000000", 4), camera("00000000", 5), camera("A", 6)];
        make_ids_unique(&mut found);
        let ids: Vec<_> = found.iter().map(|camera| camera.id.as_str()).collect();
        assert_eq!(ids, ["usb:001:004", "usb:001:005", "A"]);
    }

    #[test]
    fn a_network_camera_may_miss_two_searches() {
        let address = Ipv4Addr::new(10, 0, 0, 2);
        let mut network = NetworkSearch::default();
        network.update(vec![(address, camera("T", 0))]);
        network.update(Vec::new());
        network.update(Vec::new());
        assert_eq!(network.known.len(), 1);
        network.update(vec![(address, camera("T", 0))]);
        assert_eq!(network.known.len(), 1);
        for _ in 0..NETWORK_MISSES {
            network.update(Vec::new());
        }
        assert!(network.known.is_empty());
    }
}
