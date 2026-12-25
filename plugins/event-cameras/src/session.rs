//! One opened camera: settings, data, losses and sensor readings.

use std::time::Duration;

use augur_plugin_api::{
    BatchReadStatus, CameraConfigurationSnapshotV1, CameraSourceSession, EventBatchSink,
    FfiCdEvent, FfiExternalTriggerEvent, MonitoringSelectionV1, PacketReadStatus,
    SensorMonitoringV1, SourceLoss,
};
use neuromorphic_drivers::{
    prophesee_evk4, types, Adapter, Configuration, Device, Error, Flag, Identifier, Location,
    RingConfiguration, UsbOverflow,
};

use crate::{
    catalog::Model,
    config::{self, PixelFilter},
    scan::Found,
};

/// Packets decoded per call at most, so that a call ends under high load.
const PACKETS_PER_BATCH: usize = 16;

/// Host-side buffer. The defaults of the driver would take 512 MiB.
fn ring_configuration(model: Model) -> RingConfiguration {
    if model == Model::LucidTriton {
        // One network packet per slot, about 90 MiB.
        RingConfiguration {
            buffer_length: 1_400,
            ring_length: 1 << 16,
            parallel_submissions: 1,
        }
    } else {
        // 128 MiB.
        RingConfiguration {
            buffer_length: 1 << 17,
            ring_length: 1 << 10,
            parallel_submissions: 1 << 5,
        }
    }
}

struct Running {
    device: Device,
    flag: Flag<Error, UsbOverflow>,
    /// Decoder of cameras that do not send EVT 3.0.
    adapter: Option<Adapter>,
}

pub struct Session {
    model: Model,
    location: Location,
    configuration: Option<Configuration>,
    filter: Option<PixelFilter>,
    running: Option<Running>,
    /// Packets lost before the current start.
    lost_before: u64,
    bytes: Leftover,
    events: Vec<FfiCdEvent>,
    triggers: Vec<FfiExternalTriggerEvent>,
}

impl Session {
    pub fn new(camera: &Found) -> Self {
        Self {
            model: camera.model,
            location: camera.location,
            configuration: None,
            filter: None,
            running: None,
            lost_before: 0,
            bytes: Leftover::default(),
            events: Vec::new(),
            triggers: Vec::new(),
        }
    }
}

impl CameraSourceSession for Session {
    /// Opens the camera here rather than in `open_source`, because the driver
    /// writes some settings only while it opens a camera.
    fn start(&mut self) -> Result<(), String> {
        if self.running.is_some() {
            return Ok(());
        }
        let configuration = self
            .configuration
            .clone()
            .ok_or("the camera was started without settings")?;
        let (flag, event_loop) =
            neuromorphic_drivers::flag_and_event_loop().map_err(|error| error.to_string())?;
        let device = neuromorphic_drivers::open(
            Identifier::Location(self.location),
            Some(configuration.clone()),
            Some(ring_configuration(self.model)),
            event_loop,
            flag.clone(),
        )
        .map_err(|error| error.to_string())?;
        config::check_offsets(&configuration, &device.biases_bounds())?;
        self.bytes = Leftover::default();
        self.running = Some(Running {
            adapter: self.model.is_decoded().then(|| device.create_adapter()),
            device,
            flag,
        });
        Ok(())
    }

    /// Keeps the data that already arrived; the host fetches it afterwards.
    fn stop(&mut self) -> Result<(), String> {
        if let Some(mut running) = self.running.take() {
            if !self.model.is_decoded() {
                for _ in 0..running.device.backlog() {
                    if !running
                        .device
                        .next_packet(Duration::ZERO, &mut |packet| self.bytes.push(packet))
                    {
                        break;
                    }
                }
            }
            self.lost_before += running.device.dropped_packets();
        }
        Ok(())
    }

    fn configure(&mut self, snapshot: &CameraConfigurationSnapshotV1) -> Result<(), String> {
        let next = config::build(self.model, snapshot)?;
        let filter = if self.model.is_decoded() {
            Some(PixelFilter::new(self.model, snapshot)?)
        } else {
            None
        };
        if let (Some(running), Some(current)) = (&self.running, &self.configuration) {
            if let Some(setting) = config::needs_restart(current, &next) {
                return Err(format!(
                    "this camera takes over {setting} only when it starts. No setting was \
                     changed; stop and start the preview to apply them"
                ));
            }
            config::check_offsets(&next, &running.device.biases_bounds())?;
            running
                .device
                .update_configuration(next.clone())
                .map_err(|error| error.to_string())?;
        }
        self.configuration = Some(next);
        self.filter = filter;
        Ok(())
    }

    fn read_packet(
        &mut self,
        timeout_ms: u32,
        buffer: &mut [u8],
    ) -> Result<PacketReadStatus, String> {
        let written = match &mut self.running {
            Some(running) => {
                running.flag.load_error().map_err(|e| e.to_string())?;
                let timeout = Duration::from_millis(timeout_ms.into());
                self.bytes.fill(buffer, timeout, &mut running.device)
            }
            None => self.bytes.fill(buffer, Duration::ZERO, &mut NoPackets),
        };
        Ok(if written == 0 {
            PacketReadStatus::Timeout
        } else {
            PacketReadStatus::Ready(written)
        })
    }

    fn read_batch(
        &mut self,
        timeout_ms: u32,
        sink: &mut EventBatchSink<'_>,
    ) -> Result<BatchReadStatus, String> {
        let (Some(running), Some(filter)) = (&mut self.running, &self.filter) else {
            return Err("the camera is not running".into());
        };
        running.flag.load_error().map_err(|e| e.to_string())?;
        let adapter = running
            .adapter
            .as_mut()
            .ok_or("this camera sends raw data")?;
        self.events.clear();
        self.triggers.clear();
        let mut timeout = Duration::from_millis(timeout_ms.into());
        for _ in 0..PACKETS_PER_BATCH {
            let (events, triggers) = (&mut self.events, &mut self.triggers);
            let received = running.device.next_packet(timeout, &mut |packet| {
                decode(adapter, packet, filter, events, triggers)
            });
            if !received {
                break;
            }
            timeout = Duration::ZERO;
        }
        if self.events.is_empty() && self.triggers.is_empty() {
            return Ok(BatchReadStatus::Timeout);
        }
        sink.emit(&self.events, &self.triggers);
        Ok(BatchReadStatus::Ready)
    }

    /// Packets the computer did not fetch in time. What a camera discards
    /// before sending is not reported by any of these drivers.
    fn loss(&mut self) -> Option<SourceLoss> {
        let running = self
            .running
            .as_ref()
            .map_or(0, |running| running.device.dropped_packets());
        Some(SourceLoss {
            dropped_packets: self.lost_before + running,
        })
    }

    fn read_monitoring(
        &mut self,
        selection: MonitoringSelectionV1,
    ) -> Result<SensorMonitoringV1, String> {
        let mut monitoring = SensorMonitoringV1::default();
        match self.running.as_ref().map(|running| &running.device) {
            Some(Device::PropheseeEvk4(device)) => {
                if selection.temperature {
                    monitoring.temperature_c = match device.temperature_celsius() {
                        Ok(temperature) => Some(temperature.0),
                        // The conversion has not finished: no value this time.
                        Err(prophesee_evk4::Error::Temperature) => None,
                        Err(error) => return Err(error.to_string()),
                    };
                }
                if selection.illumination {
                    monitoring.illumination_lux = match device.illuminance() {
                        Ok(counter) => imx636_lux(counter),
                        Err(prophesee_evk4::Error::Illuminance) => None,
                        Err(error) => return Err(error.to_string()),
                    };
                }
            }
            Some(Device::LucidTriton(device)) if selection.temperature => {
                monitoring.temperature_c = Some(
                    device
                        .temperature_celsius()
                        .map_err(|error| error.to_string())?
                        .0,
                );
            }
            _ => {}
        }
        Ok(monitoring)
    }
}

/// Same conversion as for the EVK4 in AugurRS, which follows OpenEB.
fn imx636_lux(counter: u32) -> Option<f32> {
    const FULL: u32 = (1 << 27) - 1;
    let counter = counter & FULL;
    if counter == 0 || counter == FULL {
        return None;
    }
    let integration_us = counter as f32 / 100.0;
    Some(10_f32.powf(3.5 - (integration_us * 0.37).log10()))
}

/// Frames and motion data of the camera have no place in AugurRS and are
/// skipped.
fn decode(
    adapter: &mut Adapter,
    packet: &[u8],
    filter: &PixelFilter,
    events: &mut Vec<FfiCdEvent>,
    triggers: &mut Vec<FfiExternalTriggerEvent>,
) {
    let on_event = |event: types::PolarityEvent<u64, u16, u16>| {
        let (t, x, y) = (event.t, event.x, event.y);
        if filter.keeps(x, y) {
            let on = event.polarity == types::Polarity::On;
            events.push(FfiCdEvent::new(x, y, t, on.into()));
        }
    };
    let on_trigger = |trigger: types::TriggerEvent<u64, u8>| {
        let rising = trigger.polarity != types::TriggerPolarity::Falling;
        triggers.push(FfiExternalTriggerEvent::new(trigger.t, trigger.id, rising));
    };
    match adapter {
        Adapter::Dvxplorer(adapter) => adapter.convert(packet, on_event, |_| {}, on_trigger),
        Adapter::Davis346(adapter) => {
            adapter.convert(packet, on_event, |_| {}, on_trigger, |_| {});
        }
        Adapter::Evt3(_) => {}
    }
}

trait PacketSource {
    /// Hands the next packet to `receive`. `false` if none came in time.
    fn next_packet(&mut self, timeout: Duration, receive: &mut dyn FnMut(&[u8])) -> bool;
}

impl PacketSource for Device {
    fn next_packet(&mut self, timeout: Duration, receive: &mut dyn FnMut(&[u8])) -> bool {
        match self.next_with_timeout(&timeout) {
            Some(packet) => {
                receive(packet.slice);
                true
            }
            None => false,
        }
    }
}

struct NoPackets;

impl PacketSource for NoPackets {
    fn next_packet(&mut self, _: Duration, _: &mut dyn FnMut(&[u8])) -> bool {
        false
    }
}

/// Bytes that did not fit into the last host buffer.
#[derive(Default)]
struct Leftover {
    bytes: Vec<u8>,
    start: usize,
}

impl Leftover {
    fn push(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    fn take(&mut self, buffer: &mut [u8]) -> usize {
        let rest = &self.bytes[self.start..];
        let count = rest.len().min(buffer.len());
        buffer[..count].copy_from_slice(&rest[..count]);
        self.start += count;
        if self.start == self.bytes.len() {
            self.bytes.clear();
            self.start = 0;
        }
        count
    }

    /// Fills `buffer` with whole 16-bit words in the order they arrived. Waits
    /// only for the first packet, then takes what is already there.
    fn fill(
        &mut self,
        buffer: &mut [u8],
        timeout: Duration,
        source: &mut impl PacketSource,
    ) -> usize {
        let capacity = buffer.len() & !1;
        let buffer = &mut buffer[..capacity];
        let mut written = self.take(buffer);
        let mut wait = if written > 1 { Duration::ZERO } else { timeout };
        while written < capacity {
            let received = source.next_packet(wait, &mut |packet| {
                let count = packet.len().min(capacity - written);
                buffer[written..written + count].copy_from_slice(&packet[..count]);
                written += count;
                self.push(&packet[count..]);
            });
            if !received {
                break;
            }
            wait = Duration::ZERO;
        }
        if written % 2 == 1 {
            // Only possible once everything was taken: keep the half word.
            written -= 1;
            self.push(&[buffer[written]]);
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use neuromorphic_drivers::{adapters, inivation_davis346, inivation_dvxplorer};

    use super::*;
    use crate::tests::snapshot;

    impl PacketSource for VecDeque<Vec<u8>> {
        fn next_packet(&mut self, _: Duration, receive: &mut dyn FnMut(&[u8])) -> bool {
            self.pop_front().map(|packet| receive(&packet)).is_some()
        }
    }

    #[test]
    fn no_byte_is_lost_or_reordered_between_packets_and_buffers() {
        let lengths = [6, 1, 0, 3, 40, 2, 9, 1, 18];
        let mut next = 0u8;
        let mut packets: VecDeque<Vec<u8>> = lengths
            .iter()
            .map(|&length| {
                (0..length)
                    .map(|_| {
                        next += 1;
                        next
                    })
                    .collect()
            })
            .collect();
        let sent: Vec<u8> = (1..=next).collect();
        assert_eq!(sent.len() % 2, 0);

        for size in [2, 7, 16, 1_000] {
            let mut packets = packets.clone();
            let mut leftover = Leftover::default();
            let mut received = Vec::new();
            loop {
                let mut buffer = vec![0; size];
                let count = leftover.fill(&mut buffer, Duration::ZERO, &mut packets);
                assert_eq!(count % 2, 0, "whole words only");
                if count == 0 {
                    break;
                }
                received.extend_from_slice(&buffer[..count]);
            }
            assert_eq!(received, sent, "buffer of {size} bytes");
        }

        // Data kept at the stop is still delivered afterwards.
        let mut leftover = Leftover::default();
        while packets.next_packet(Duration::ZERO, &mut |packet| leftover.push(packet)) {}
        let mut buffer = [0; 1_000];
        let count = leftover.fill(&mut buffer, Duration::ZERO, &mut NoPackets);
        assert_eq!(&buffer[..count], sent);
    }

    fn bytes(words: &[u16]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    fn decode_all(model: Model, adapter: Adapter, words: &[u16]) -> Vec<(u16, u16, u64, u8)> {
        let mut snapshot = snapshot(model);
        snapshot.roi.width -= 1;
        snapshot.masked_pixels = vec![(3, 9)];
        let filter = PixelFilter::new(model, &snapshot).unwrap();
        let (mut adapter, mut events, mut triggers) = (adapter, Vec::new(), Vec::new());
        decode(
            &mut adapter,
            &bytes(words),
            &filter,
            &mut events,
            &mut triggers,
        );
        events
            .iter()
            .map(|event| (event.x, event.y, event.timestamp_us(), event.polarity))
            .collect()
    }

    #[test]
    fn dvxplorer_events_are_decoded_and_filtered() {
        let adapter = adapters::dvxplorer::Adapter::new(
            inivation_dvxplorer::DvsOrientation {
                flip_x: false,
                flip_y: false,
                invert_xy: false,
            },
            inivation_dvxplorer::ImuOrientation {
                flip_x: false,
                flip_y: false,
                flip_z: false,
            },
        );
        let words = [
            0x8000 | 25,    // time
            0x4000 | 1,     // rows 8 to 15
            0x1000 | 3,     // column 3
            0x3000 | 0b110, // ON at rows 9 (masked) and 10
            0x3000 | 0x101, // OFF at row 8
            0x1000 | 639,   // outside the region of interest
            0x3000 | 0b1,   //
            0x7001,         // 32.768 ms later
            0x1000 | 5,     //
            0x3000 | 0x80,  // ON at row 15
        ];
        assert_eq!(
            decode_all(Model::DvXplorer, adapter.into(), &words),
            [(3, 10, 25, 1), (3, 8, 25, 0), (5, 15, 32_768, 1)]
        );
    }

    #[test]
    fn davis_events_are_decoded_and_filtered() {
        let adapter = adapters::davis346::Adapter::new(
            false,
            inivation_davis346::ApsOrientation {
                flip_x: false,
                flip_y: false,
                invert_xy: false,
            },
            inivation_davis346::ImuOrientation {
                flip_x: false,
                flip_y: false,
                flip_z: false,
            },
            inivation_davis346::ImuType::None,
        );
        let words = [
            0x8000 | 7,
            0x1000 | 9,
            0x3000 | 2,
            0x3000 | 3, // masked
            0x2000 | 4,
            0x3000 | 345, // outside the region of interest
        ];
        assert_eq!(
            decode_all(Model::Davis346, adapter.into(), &words),
            [(2, 9, 7, 1), (4, 9, 7, 0)]
        );
    }

    #[test]
    fn illumination_needs_a_finished_measurement() {
        assert_eq!(imx636_lux(0), None);
        assert_eq!(imx636_lux((1 << 27) - 1), None);
        assert!(imx636_lux(10_000).unwrap() > imx636_lux(100_000).unwrap());
    }
}
