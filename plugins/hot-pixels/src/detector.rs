//! The detection itself, independent of the plugin interface.

use std::ops::RangeInclusive;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub smoothing_frames: u16,
    pub threshold_factor: f32,
    pub min_events: u16,
}

impl Settings {
    pub const SMOOTHING_FRAMES: RangeInclusive<u16> = 4..=64;
    pub const THRESHOLD_FACTOR: RangeInclusive<f32> = 2.0..=50.0;
    pub const MIN_EVENTS: RangeInclusive<u16> = 1..=100;
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            smoothing_frames: 16,
            threshold_factor: 10.0,
            min_events: 5,
        }
    }
}

/// Keeps an exponential moving average of the event count of every pixel. A
/// pixel is hot while its average is far above the average of the whole frame.
#[derive(Debug, Default)]
pub struct Detector {
    pub settings: Settings,
    averages: Vec<f32>,
    width: u16,
    detected: Vec<(u16, u16)>,
}

impl Detector {
    /// Hot pixels in the last frame as `(x, y)`.
    pub fn detected(&self) -> &[(u16, u16)] {
        &self.detected
    }

    pub fn process(&mut self, width: u16, counts: &[u16]) {
        self.detected.clear();
        if width == 0 || counts.is_empty() {
            return;
        }
        if self.width != width || self.averages.len() != counts.len() {
            self.width = width;
            self.averages = vec![0.0; counts.len()];
        }

        let weight = 1.0 / f32::from(self.settings.smoothing_frames.max(1));
        let mut sum = 0.0_f64;
        for (average, &count) in self.averages.iter_mut().zip(counts) {
            *average += weight * (f32::from(count) - *average);
            sum += f64::from(*average);
        }
        let mean = (sum / counts.len() as f64) as f32;
        let threshold =
            (mean * self.settings.threshold_factor).max(f32::from(self.settings.min_events));

        let width = usize::from(width);
        self.detected.extend(
            self.averages
                .iter()
                .enumerate()
                .filter(|(_, average)| **average >= threshold)
                .map(|(index, _)| ((index % width) as u16, (index / width) as u16)),
        );
    }

    pub fn reset(&mut self) {
        self.averages.clear();
        self.detected.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detector(settings: Settings) -> Detector {
        Detector {
            settings,
            ..Detector::default()
        }
    }

    #[test]
    fn finds_a_pixel_that_keeps_firing() {
        let mut detector = detector(Settings {
            smoothing_frames: 4,
            threshold_factor: 5.0,
            min_events: 5,
        });
        let mut counts = vec![0; 16];
        counts[6] = 40;
        for _ in 0..4 {
            detector.process(4, &counts);
        }
        assert_eq!(detector.detected(), [(2, 1)]);

        detector.reset();
        assert!(detector.detected().is_empty());
    }

    #[test]
    fn ignores_a_scene_that_is_busy_everywhere() {
        let mut detector = detector(Settings {
            smoothing_frames: 4,
            threshold_factor: 2.0,
            min_events: 1,
        });
        for _ in 0..8 {
            detector.process(4, &[8; 16]);
        }
        assert!(detector.detected().is_empty());
    }

    #[test]
    fn a_single_burst_does_not_count() {
        let mut detector = Detector::default();
        let mut counts = vec![0; 16];
        counts[3] = 60;
        detector.process(4, &counts);
        assert!(detector.detected().is_empty(), "average is below 5 events");
        for _ in 0..4 {
            detector.process(4, &[0; 16]);
        }
        assert!(detector.detected().is_empty());
    }

    #[test]
    fn starts_over_when_the_frame_size_changes() {
        let mut detector = Detector::default();
        let mut counts = vec![0; 16];
        counts[0] = 500;
        detector.process(4, &counts);
        assert_eq!(detector.detected(), [(0, 0)]);
        detector.process(2, &[0; 4]);
        assert!(detector.detected().is_empty());
    }
}
