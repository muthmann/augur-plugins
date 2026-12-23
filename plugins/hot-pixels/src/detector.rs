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
/// pixel is hot while its average is far above the average of the whole frame
/// and of the pixels around it. The second condition separates it from moving
/// objects, which make neighboring pixels fire together.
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
                .filter(|&(index, &average)| {
                    average >= threshold
                        && average
                            >= self.settings.threshold_factor
                                * second_busiest_neighbor(&self.averages, width, index)
                })
                .map(|(index, _)| ((index % width) as u16, (index / width) as u16)),
        );
    }

    pub fn reset(&mut self) {
        self.averages.clear();
        self.detected.clear();
    }
}

/// The second-highest average among the up to eight pixels around `index`.
///
/// The highest is ignored so that two hot pixels side by side are still found.
fn second_busiest_neighbor(averages: &[f32], width: usize, index: usize) -> f32 {
    let (x, y) = (index % width, index / width);
    let (mut highest, mut second) = (0.0_f32, 0.0_f32);
    for row in y.saturating_sub(1)..=(y + 1).min((averages.len() - 1) / width) {
        for column in x.saturating_sub(1)..=(x + 1).min(width - 1) {
            let neighbor = row * width + column;
            if neighbor == index {
                continue;
            }
            let Some(&average) = averages.get(neighbor) else {
                continue;
            };
            if average > highest {
                second = highest;
                highest = average;
            } else if average > second {
                second = average;
            }
        }
    }
    second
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

    /// Event counts of an otherwise silent 32x32 frame.
    fn frame(active: impl IntoIterator<Item = (usize, usize)>) -> Vec<u16> {
        let mut counts = vec![0; 32 * 32];
        for (x, y) in active {
            counts[y * 32 + x] = 40;
        }
        counts
    }

    #[test]
    fn ignores_an_object_in_front_of_a_silent_background() {
        let mut detector = Detector::default();
        let object = (10..16).flat_map(|y| (10..16).map(move |x| (x, y)));
        for _ in 0..32 {
            detector.process(32, &frame(object.clone()));
        }
        assert!(detector.detected().is_empty());
    }

    #[test]
    fn finds_hot_pixels_next_to_each_other_and_in_the_corners() {
        let hot = [(0, 0), (31, 0), (20, 7), (21, 7), (31, 31)];
        let mut detector = Detector::default();
        for _ in 0..32 {
            detector.process(32, &frame(hot));
        }
        assert_eq!(detector.detected().len(), hot.len());
        for (x, y) in hot {
            assert!(detector.detected().contains(&(x as u16, y as u16)));
        }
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
