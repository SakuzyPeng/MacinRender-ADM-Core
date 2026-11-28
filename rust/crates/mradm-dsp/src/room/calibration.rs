//! Electrical trims at the inputs of a measured virtual speaker array.
use super::resources::{Array, integer, number};
use crate::{Error, Result};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeakerLayout {
    SevenOneFour,
    NineOneSix,
    TwentyTwoTwo,
}

impl SpeakerLayout {
    pub const ALL: [Self; 3] = [Self::SevenOneFour, Self::NineOneSix, Self::TwentyTwoTwo];
    pub fn id(self) -> &'static str {
        match self {
            Self::SevenOneFour => "7.1.4",
            Self::NineOneSix => "9.1.6",
            Self::TwentyTwoTwo => "22.2",
        }
    }
    pub fn channels(self) -> usize {
        match self {
            Self::SevenOneFour => 12,
            Self::NineOneSix => 16,
            Self::TwentyTwoTwo => 24,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Feed {
    pub layout: SpeakerLayout,
    /// Zero-based channel in mradm's WAVE order, independent of source enumeration.
    pub channel: u8,
}

impl Feed {
    pub fn dual_lfe(self) -> Option<usize> {
        match (self.layout, self.channel) {
            (SpeakerLayout::TwentyTwoTwo, 3) => Some(0),
            (SpeakerLayout::TwentyTwoTwo, 9) => Some(1),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Speaker {
    pub feed: Feed,
    pub nominal: [f32; 3],
    /// Producer or label-derived nominal position routed to the measured speaker.
    pub source_nominal: Option<[f32; 3]>,
}

pub fn same_position(a: [f32; 3], b: [f32; 3]) -> bool {
    a.into_iter().zip(b).all(|(x, y)| (x - y).abs() <= 1e-4)
}

impl Speaker {
    pub fn position(self, authored: [f32; 3]) -> [f32; 3] {
        if self
            .source_nominal
            .is_some_and(|p| same_position(p, authored))
        {
            self.nominal
        } else {
            authored
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Trim {
    pub delay: usize,
    pub gain: f64,
}

#[derive(Clone)]
pub struct SpatialLfe {
    /// Listener-relative Cartesian position in ADM axes, in metres.
    pub position: [f32; 3],
    pub fir: Vec<f32>,
    pub trim: Trim,
}

fn read_fir(
    asset: &Value,
    rate: u32,
    read: &mut impl FnMut(&str, usize) -> Result<Vec<u8>>,
) -> Result<Vec<f32>> {
    let invalid = || Error::InvalidArgument("Invalid room speaker calibration FIR");
    let shape = asset["shape"]
        .as_array()
        .filter(|s| s.len() == 1)
        .ok_or_else(invalid)?;
    integer(&shape[0], 2 * rate as usize)?;
    let (_, impulse) = Array::f64(asset, read)?;
    if impulse.iter().any(|v| !(*v as f32).is_finite()) {
        return Err(invalid());
    }
    Ok(impulse.into_iter().map(|v| v as f32).collect())
}

#[derive(Clone)]
pub struct Calibration {
    layouts: [Vec<Trim>; 3],
    pub lfe: Vec<f32>,
    pub spatial_lfe: Option<[SpatialLfe; 2]>,
    pub max_delay: usize,
    tails: [usize; 3],
}

impl Calibration {
    pub fn parse(
        value: &Value,
        rate: u32,
        read: &mut impl FnMut(&str, usize) -> Result<Vec<u8>>,
    ) -> Result<Self> {
        let invalid = || Error::InvalidArgument("Invalid room speaker calibration");
        let spatial = value.get("spatial_lfe");
        if value["version"] != if spatial.is_some() { 2 } else { 1 } {
            return Err(invalid());
        }
        let sets = value["layouts"].as_object().ok_or_else(invalid)?;
        if sets.is_empty()
            || sets
                .keys()
                .any(|id| !SpeakerLayout::ALL.iter().any(|l| l.id() == id))
        {
            return Err(invalid());
        }
        let mut layouts: [Vec<Trim>; 3] = Default::default();
        let mut max_delay = 0;
        for layout in SpeakerLayout::ALL {
            let Some(entries) = sets.get(layout.id()) else {
                continue;
            };
            let entries = entries
                .as_array()
                .filter(|v| v.len() == layout.channels())
                .ok_or_else(invalid)?;
            for row in entries {
                let delay = integer(&row["delay_frames"], rate as usize)?;
                let gain = libm::pow(10., number(&row["gain_db"])? / 20.);
                if !(gain as f32).is_finite() || gain <= 0. {
                    return Err(invalid());
                }
                max_delay = max_delay.max(delay);
                layouts[layout as usize].push(Trim { delay, gain });
            }
        }
        let spatial_lfe = if let Some(data) = spatial {
            let entries = data
                .as_object()
                .filter(|m| m.len() == 2)
                .ok_or_else(invalid)?;
            let trims = &layouts[SpeakerLayout::TwentyTwoTwo as usize];
            let mut sub = |name: &str, channel: usize| -> Result<SpatialLfe> {
                let row = entries.get(name).ok_or_else(invalid)?;
                let trim = *trims.get(channel).ok_or_else(invalid)?;
                let az = number(&row["azimuth"])?;
                let el = number(&row["elevation"])?;
                let distance = number(&row["distance_metres"])?;
                if !(-180. ..=180.).contains(&az) || !(-90. ..=90.).contains(&el) || distance <= 0.
                {
                    return Err(invalid());
                }
                Ok(SpatialLfe {
                    position: super::loading::polar(az as f32, el as f32, distance as f32)?,
                    trim,
                    fir: read_fir(&row["fir"], rate, read)?,
                })
            };
            Some([sub("LFE1", 3)?, sub("LFE2", 9)?])
        } else {
            None
        };
        let lfe = read_fir(&value["lfe_fir"], rate, read)?;
        let tails = SpeakerLayout::ALL.map(|layout| {
            layouts[layout as usize]
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let dual = Feed {
                        layout,
                        channel: i as u8,
                    }
                    .dual_lfe();
                    let taps = match (dual, &spatial_lfe) {
                        (Some(side), Some(pair)) => pair[side].fir.len(),
                        _ if i == 3 || dual.is_some() => lfe.len(),
                        _ => 1,
                    };
                    t.delay + taps - 1
                })
                .max()
                .unwrap_or(0)
        });
        Ok(Self {
            layouts,
            lfe,
            spatial_lfe,
            max_delay,
            tails,
        })
    }
    pub fn trim(&self, feed: Feed) -> Option<Trim> {
        self.layouts[feed.layout as usize]
            .get(usize::from(feed.channel))
            .copied()
    }
    pub fn layouts(&self) -> impl Iterator<Item = SpeakerLayout> + '_ {
        SpeakerLayout::ALL
            .into_iter()
            .filter(|l| !self.layouts[*l as usize].is_empty())
    }
    pub fn tail_for_layouts(&self, mask: u8) -> usize {
        SpeakerLayout::ALL
            .into_iter()
            .filter(|l| mask & (1 << *l as usize) != 0)
            .map(|l| self.tails[l as usize])
            .max()
            .unwrap_or(0)
    }
}

/// Limit the rate of change of a moving speaker's delay to 1/128 sample per
/// sample. A constant tone moves by at most 13.6 cents during the transition.
const DELAY_SLEW_PERIOD: usize = 128;

struct MovingTrim {
    target: Trim,
    delay: f64,
    gain: f64,
    delay_step: f64,
    gain_step: f64,
    remaining: usize,
    support: usize,
}

impl MovingTrim {
    fn new(target: Trim) -> Self {
        Self {
            target,
            delay: target.delay as f64,
            gain: target.gain,
            delay_step: 0.,
            gain_step: 0.,
            remaining: 0,
            support: target.delay,
        }
    }

    fn next(&mut self, target: Trim, fade_frames: usize) -> (f64, f64, usize) {
        if self.target != target {
            self.target = target;
            let travel = target.delay as f64 - self.delay;
            self.remaining =
                fade_frames.max((travel.abs() * DELAY_SLEW_PERIOD as f64).ceil() as usize);
            self.delay_step = travel / self.remaining as f64;
            self.gain_step = (target.gain - self.gain) / self.remaining as f64;
            // Reversing at a fractional delay must keep the same interpolation
            // stencil. Session tail accounting includes all previous bindings.
            self.support = self.support.max(target.delay);
        }
        let current = (self.delay, self.gain, self.support);
        if self.remaining != 0 {
            self.remaining -= 1;
            if self.remaining == 0 {
                self.delay = target.delay as f64;
                self.gain = target.gain;
            } else {
                self.delay += self.delay_step;
                self.gain += self.gain_step;
            }
        }
        current
    }
}

/// A source keeps its role and its session's rendering flow until reset. Fixed
/// feeds use the ring for scheduled emissions; moving full-range Scene speakers
/// use it for raw PCM so a single read position can follow the electrical trim.
pub(super) struct FeedDelay {
    ring: Vec<f32>,
    cursor: usize,
    remaining: usize,
    moving: Option<MovingTrim>,
}
impl FeedDelay {
    pub fn new(maximum: usize) -> Self {
        Self {
            ring: vec![0.; maximum + 1],
            cursor: 0,
            remaining: 0,
            moving: None,
        }
    }
    pub fn reset(&mut self) {
        self.ring.fill(0.);
        self.cursor = 0;
        self.remaining = 0;
        self.moving = None;
    }
    pub fn is_empty(&self) -> bool {
        self.remaining == 0 && self.moving.is_none()
    }
    fn advance(&mut self) {
        self.cursor += 1;
        if self.cursor == self.ring.len() {
            self.cursor = 0;
        }
    }
    pub fn next(&mut self, sample: f32, trim: Option<Trim>) -> f32 {
        let scaled = trim.map_or(0., |t| (f64::from(sample) * t.gain) as f32);
        let delay = trim.map_or(0, |t| t.delay);
        if self.ring.len() == 1 {
            return scaled;
        }
        self.remaining = self.remaining.saturating_sub(1);
        if scaled != 0. {
            self.remaining = self.remaining.max(delay);
        }
        let due = std::mem::take(&mut self.ring[self.cursor]);
        let out = if delay == 0 {
            due + scaled
        } else {
            let mut index = self.cursor + delay;
            if index >= self.ring.len() {
                index -= self.ring.len();
            }
            self.ring[index] += scaled;
            due
        };
        self.advance();
        out
    }

    pub fn next_scene_speaker(
        &mut self,
        sample: f32,
        trim: Option<Trim>,
        fade_frames: usize,
    ) -> f32 {
        let target = trim.unwrap_or(Trim { delay: 0, gain: 1. });
        let (delay, gain, support) = self
            .moving
            .get_or_insert_with(|| MovingTrim::new(target))
            .next(target, fade_frames);
        self.ring[self.cursor] = sample;
        let read = |age: usize| {
            let index = if age <= self.cursor {
                self.cursor - age
            } else {
                self.ring.len() - (age - self.cursor)
            };
            f64::from(self.ring[index])
        };
        let k = delay as usize;
        let f = delay - k as f64;
        let b = read(k);
        let value = if f == 0. {
            b
        } else if k == 0 || k + 2 > support {
            b + f * (read(k + 1) - b)
        } else {
            // Four-point Lagrange interpolation. The two end intervals use
            // linear interpolation to preserve causality and the declared tail.
            let a = -f * (f - 1.) * (f - 2.) / 6.;
            let c = -(f + 1.) * f * (f - 2.) / 2.;
            let d = (f + 1.) * f * (f - 1.) / 6.;
            b + a * (read(k - 1) - b) + c * (read(k + 1) - b) + d * (read(k + 2) - b)
        };
        self.advance();
        (value * gain) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reassignment_drains_samples_at_their_original_delays() {
        let mut delay = FeedDelay::new(3);
        let trim = |delay, gain| Some(Trim { delay, gain });
        assert_eq!(delay.next(1., trim(3, 2.)), 0.);
        assert_eq!(delay.next(4., trim(2, 0.5)), 0.);
        assert_eq!(delay.next(9., None), 0.);
        assert_eq!(delay.next(8., trim(0, 0.25)), 6.);
        assert!(delay.is_empty());
        delay.next(1., trim(3, 1.));
        delay.reset();
        assert!((0..5).all(|_| delay.next(0., None) == 0.));
    }
    #[test]
    fn moving_speaker_keeps_one_continuous_signal_through_both_boundaries() {
        for (rate, frames) in [(48000, 223), (96000, 446)] {
            let trim = Some(Trim {
                delay: frames,
                gain: 0.625,
            });
            let mut line = FeedDelay::new(frames);
            let fade = super::super::filter_fade(rate);
            let transition = frames * DELAY_SLEW_PERIOD;
            for i in 0..=frames {
                assert_eq!(
                    line.next_scene_speaker(1., trim, fade),
                    if i == frames { 0.625 } else { 0. }
                );
            }
            for (target, endpoint) in [(None, 1.), (trim, 0.625)] {
                let mut previous = line.next_scene_speaker(1., target, fade);
                for _ in 0..transition {
                    let y = line.next_scene_speaker(1., target, fade);
                    assert!((0.625..=1.).contains(&y));
                    assert!((y - previous).abs() < 0.0001);
                    previous = y;
                }
                assert_eq!(previous, endpoint);
            }
            line.reset();
            assert_eq!(line.next_scene_speaker(0.75, None, fade), 0.75);
        }
    }

    #[test]
    fn moving_speaker_read_time_is_monotonic_when_the_target_reverses() {
        let trim = Some(Trim { delay: 8, gain: 1. });
        let mut line = FeedDelay::new(8);
        let mut previous = 0.;
        for i in 0..4096 {
            let target = if (13..313).contains(&i) || (390..1900).contains(&i) {
                trim
            } else {
                None
            };
            // Linear input exposes the read timestamp, including interpolation at wraparound.
            let y = line.next_scene_speaker(i as f32, target, 16);
            if i > 0 {
                let advance = y - previous;
                assert!((1. - 1. / 128. - 0.00025..=1. + 1. / 128. + 0.00025).contains(&advance));
            }
            if (1450..1900).contains(&i) {
                assert_eq!(y, (i - 8) as f32);
            }
            previous = y;
        }
        assert_eq!(previous, 4095.);
    }

    #[test]
    fn a_zero_delay_speaker_smooths_only_the_gain_and_reset_clears_audio() {
        let mut line = FeedDelay::new(0);
        let trim = Some(Trim {
            delay: 0,
            gain: 0.5,
        });
        assert_eq!(line.next_scene_speaker(1., None, 4), 1.);
        let fade = std::array::from_fn::<_, 5, _>(|_| line.next_scene_speaker(1., trim, 4));
        assert_eq!(fade, [1., 0.875, 0.75, 0.625, 0.5]);
        let mut delayed = FeedDelay::new(4);
        delayed.next_scene_speaker(1., Some(Trim { delay: 4, gain: 1. }), 4);
        delayed.reset();
        assert!((0..8).all(|_| delayed.next_scene_speaker(0., None, 4) == 0.));
    }
    #[test]
    fn rejects_bad_tables_and_firs_before_loading_audio() {
        let base: Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/room/variant-manifests/speaker-room.json"
        ))
        .unwrap();
        for (key, value) in [
            ("version", serde_json::json!(2)),
            ("layouts", serde_json::json!({"5.1":[]})),
            ("layouts", serde_json::json!({"7.1.4":[]})),
            ("lfe_fir", serde_json::json!({"shape":[96001]})),
        ] {
            let mut v = base["speaker_calibration"].clone();
            v[key] = value;
            assert!(Calibration::parse(&v, 48000, &mut |_, _| panic!("unexpected read")).is_err());
        }
    }
}
