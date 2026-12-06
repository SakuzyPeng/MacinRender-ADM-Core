//! Stateful source session with one canonical-block FIFO. The FIFO declares
//! 256 frames of processing latency; it makes fragmented input bit-identical.
use super::{
    BLOCK,
    calibration::{Calibration, Feed, FeedDelay, SpatialLfe, Speaker, Trim, same_position},
    control::{self, Control, RoomCommand, RoomDescription, RoomOverride, State},
    geometry::{self, Position, WeightedPosition},
    partition::{Dynamic, Long, LongFilters},
    prepared::{PreparedRoom, ResponseWork},
    quality::Quality,
    signal::{self, Emitter, WorldTail},
    source_levels::Gains,
    spatial::{MAX_SAMPLES, Shape},
};
use crate::{Error, Result, diffuse::DiffuseDelay};
use rayon::prelude::*;
use std::sync::{Arc, Mutex};

pub const MAX_SOURCES: usize = 512;

pub struct PreparedSet {
    #[cfg(feature = "room-gpu-experiment")]
    gpu_factory: Option<Arc<dyn super::gpu_experiment::Factory>>,
    #[cfg(feature = "room-gpu-experiment")]
    eq_stagger: bool,
    #[cfg(feature = "room-gpu-experiment")]
    voice_chunk: usize,
    #[cfg(feature = "room-gpu-experiment")]
    compact_control: bool,
    pub room: Arc<PreparedRoom>,
    pub lfe: Arc<LongFilters>,
    speaker_lfe: Option<Arc<LongFilters>>,
    spatial_lfe: Vec<Arc<LongFilters>>,
    workers: Arc<super::workers::Workers>,
}
impl PreparedSet {
    pub fn new(room: Arc<PreparedRoom>) -> Result<Self> {
        let reference = room.profile.reference_distance as f32;
        let source = geometry::position(&room.profile, [0., reference, 0.], 1., [1., 0., 0.])?;
        let response = signal::impulse(room.clone(), source, [0.; 3])?;
        let mean: Vec<_> = response
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| (v[0] + v[1]) * 0.5)
            .collect();
        let lfe = LongFilters::with_policy(1, &mean, room.quality.fft())?;
        let speaker_lfe = room
            .profile
            .calibration
            .as_ref()
            .map(|c| LongFilters::with_policy(1, &c.lfe, room.quality.fft()))
            .transpose()?;
        let mut spatial_lfe = Vec::new();
        if let Some(pair) = room
            .profile
            .calibration
            .as_ref()
            .and_then(|c| c.spatial_lfe.as_ref())
        {
            for sub in pair {
                let p = geometry::position(&room.profile, sub.position, 1., [1., 0., 0.])?;
                let requested = crate::geometry::norm(sub.position.map(f64::from));
                if (p.distance - requested).abs() > 1e-6 {
                    return Err(Error::InvalidArgument(
                        "Spatial LFE position outside the usable room",
                    ));
                }
                spatial_lfe.push(LongFilters::with_policy(1, &sub.fir, room.quality.fft())?);
            }
        }
        Ok(Self {
            #[cfg(feature = "room-gpu-experiment")]
            gpu_factory: None,
            #[cfg(feature = "room-gpu-experiment")]
            eq_stagger: false,
            #[cfg(feature = "room-gpu-experiment")]
            voice_chunk: 0,
            #[cfg(feature = "room-gpu-experiment")]
            compact_control: false,
            room,
            lfe,
            speaker_lfe,
            spatial_lfe,
            workers: super::workers::shared()?,
        })
    }
    #[cfg(feature = "room-gpu-experiment")]
    pub fn with_gpu_experiment(
        &self,
        factory: Arc<dyn super::gpu_experiment::Factory>,
    ) -> Result<Self> {
        if self.room.quality != Quality::Realtime || self.room.early_channels() != 2 {
            return Err(Error::Unsupported(
                "GPU experiment requires realtime binaural paths",
            ));
        }
        if self.room.profile.surfaces.is_some() {
            return Err(Error::Unsupported(
                "CUDA does not implement hybrid-shoebox-v2 surface hits",
            ));
        }
        Ok(Self {
            gpu_factory: Some(factory),
            eq_stagger: false,
            voice_chunk: 0,
            compact_control: false,
            room: self.room.clone(),
            lfe: self.lfe.clone(),
            speaker_lfe: self.speaker_lfe.clone(),
            spatial_lfe: self.spatial_lfe.clone(),
            workers: self.workers.clone(),
        })
    }
    #[cfg(feature = "room-gpu-experiment")]
    pub fn with_gpu_tuning(mut self, eq_stagger: bool, voice_chunk: usize) -> Result<Self> {
        if self.gpu_factory.is_none() || !matches!(voice_chunk, 0 | 4) {
            return Err(Error::InvalidArgument(
                "GPU tuning requires an experiment backend",
            ));
        }
        self.eq_stagger = eq_stagger;
        self.voice_chunk = voice_chunk;
        Ok(self)
    }
    #[cfg(feature = "room-gpu-experiment")]
    pub fn with_gpu_compact_control(&self) -> Result<Self> {
        if self.gpu_factory.is_none() {
            return Err(Error::InvalidArgument(
                "Compact GPU control requires a GPU backend",
            ));
        }
        Ok(Self {
            gpu_factory: self.gpu_factory.clone(),
            eq_stagger: self.eq_stagger,
            voice_chunk: self.voice_chunk,
            compact_control: true,
            room: self.room.clone(),
            lfe: self.lfe.clone(),
            speaker_lfe: self.speaker_lfe.clone(),
            spatial_lfe: self.spatial_lfe.clone(),
            workers: self.workers.clone(),
        })
    }
    fn electrical_tail(&self, layouts: u8) -> usize {
        self.room
            .profile
            .calibration
            .as_ref()
            .map_or(0, |c| c.tail_for_layouts(layouts))
    }
    pub fn tail_frames(&self) -> usize {
        self.tail_for_layouts(u8::MAX)
    }
    fn tail_for_layouts(&self, layouts: u8) -> usize {
        self.electrical_tail(layouts)
            + (self.room.history_frames() + super::diffuse_tail(self.room.profile.sample_rate))
                .max(self.lfe.taps - 1)
            + BLOCK
    }
    pub fn preroll_frames(&self) -> usize {
        self.room
            .preroll_frames()
            .saturating_add(super::diffuse_tail(self.room.profile.sample_rate))
            .max(self.lfe.history_frames() + BLOCK)
            + self.speaker_lfe.as_ref().map_or(0, |f| {
                self.spatial_lfe
                    .iter()
                    .map(|s| s.history_frames())
                    .max()
                    .unwrap_or(0)
                    .max(f.history_frames())
                    + self.room.profile.calibration.as_ref().unwrap().max_delay
            })
    }
}

struct HeadSignal {
    convolution: Dynamic,
    filter: Vec<f32>,
    query: Vec<f32>,
    shape: Option<Shape>,
    face: usize,
    previous: [f64; 3],
    until: u64,
}
impl HeadSignal {
    fn new(room: &PreparedRoom) -> Result<Self> {
        let taps = room.short_taps;
        Ok(Self {
            convolution: Dynamic::with_rate(2, taps, room.quality.fft(), room.profile.sample_rate)?,
            filter: vec![0.; 2 * taps],
            query: vec![0.; 2 * room.hrir.output_taps],
            shape: None,
            face: usize::MAX,
            previous: [1., 0., 0.],
            until: 0,
        })
    }
    fn reset(&mut self) {
        self.convolution.reset();
        self.shape = None;
        self.previous = [1., 0., 0.];
        self.until = 0;
    }
    // Explicit state and prepared scratch avoid allocations in the processing path.
    #[allow(clippy::too_many_arguments)]
    fn update(
        &mut self,
        room: &PreparedRoom,
        shape: Shape,
        previous: [f64; 3],
        metres: f64,
        scene: bool,
        samples: &mut [WeightedPosition; MAX_SAMPLES],
        work: &mut ResponseWork,
    ) -> Result<()> {
        let effective_direction = shape.primary(&room.profile, metres, previous)?.direction;
        if self.shape == Some(shape) && self.previous == effective_direction {
            return Ok(());
        }
        let count = shape.samples(&room.profile, metres, previous, scene, samples)?;
        self.previous = effective_direction;
        self.filter.fill(0.);
        let n = room.hrir.output_taps;
        let taps = room.short_taps;
        for source in &samples[..count] {
            work.direct_hrir(
                room,
                source.position.direction,
                source.position.distance,
                &mut self.face,
                &mut self.query,
            )?;
            let arrival =
                source.position.distance / room.profile.speed * f64::from(room.profile.sample_rate);
            let integer = libm::floor(arrival) as usize;
            let mut kernel = [0.; super::hrir::FRACTIONAL_TAPS];
            room.propagation_kernel(
                f64::from((arrival - integer as f64) as f32),
                false,
                &mut kernel,
            );
            let gain =
                (room.profile.reference_distance / source.position.distance) as f32 * source.weight;
            let begin = integer + room.profile.alignment_guard + room.profile.band_offset;
            for ear in 0..2 {
                for i in 0..n {
                    for (j, coefficient) in kernel.iter().enumerate() {
                        self.filter[ear * taps + begin + i + j] +=
                            (self.query[ear * n + i] * *coefficient) * gain;
                    }
                }
            }
        }
        self.convolution.set_target(&self.filter)?;
        self.shape = Some(shape);
        Ok(())
    }
}

struct Slot {
    description: RoomDescription,
    feeds: [Option<Feed>; BLOCK],
    screen: super::screen::Mapping,
    automatic: bool,
    previous_screens: Vec<bool>,
    last_screen: bool,
    screen_input: Option<[f32; 3]>,
    screen_position: [f32; 3],
    control: Control,
    live: Control,
    live_target: State,
    query_cache: Arc<Mutex<super::hrir::QueryCache>>,
    diffuse: DiffuseDelay,
    states: Vec<State>,
    directions: Vec<[f64; 3]>,
    last_direction: [f64; 3],
    last_position: Option<([f32; 3], bool)>,
    world: [f32; BLOCK],
    head: [f32; BLOCK],
    head_signal: HeadSignal,
    /// This source's own update points in the current canonical block: its
    /// geometry events, initial command and live override changes (ADR 0019).
    marks: [bool; BLOCK],
    moving: [bool; BLOCK],
    hard: [bool; BLOCK],
    discrete: Option<(u64, [u32; 4])>,
    quality: Quality,
    active: bool,
    born: u64,
    retired_at: Option<u64>,
    lock_initialized: bool,
    lock_history: Vec<u8>,
    lock_position: usize,
    lock_sum: usize,
}
impl Slot {
    fn new(
        description: RoomDescription,
        room: &PreparedRoom,
        born: u64,
        automatic: bool,
    ) -> Result<Self> {
        let state = State {
            position: description.position,
            ..State::default()
        };
        let query_cache = Arc::new(Mutex::new(super::hrir::QueryCache::new(
            &room.hrir,
            if description.role == 2 {
                0
            } else {
                room.images.len()
            },
        )));
        drop(query_cache.lock().unwrap());
        Ok(Self {
            description,
            feeds: [None; BLOCK],
            screen: super::screen::Mapping::new(description.screens)?,
            automatic,
            previous_screens: vec![false; BLOCK],
            last_screen: false,
            screen_input: None,
            screen_position: [0.; 3],
            control: Control::new(state),
            live: Control::new(control::neutral_override()),
            live_target: control::neutral_override(),
            query_cache,
            diffuse: DiffuseDelay::with_sample_rate(room.profile.sample_rate)?,
            states: vec![state; BLOCK],
            directions: vec![[1., 0., 0.]; BLOCK],
            last_direction: [1., 0., 0.],
            last_position: None,
            world: [0.; BLOCK],
            head: [0.; BLOCK],
            head_signal: HeadSignal::new(room)?,
            marks: [false; BLOCK],
            moving: [false; BLOCK],
            hard: [false; BLOCK],
            discrete: None,
            quality: room.quality,
            active: true,
            born,
            retired_at: None,
            lock_initialized: false,
            lock_history: vec![0; super::filter_fade(room.profile.sample_rate)],
            lock_position: 0,
            lock_sum: 0,
        })
    }
    fn reset(&mut self) {
        self.control.initialize(State {
            position: self.description.position,
            ..State::default()
        });
        self.feeds.fill(None);
        self.diffuse.reset();
        self.live.initialize(self.live_target);
        self.head_signal.reset();
        self.marks.fill(false);
        self.moving.fill(false);
        self.hard.fill(false);
        self.discrete = None;
        self.world.fill(0.);
        self.head.fill(0.);
        self.lock_initialized = false;
        self.lock_position = 0;
        self.lock_sum = 0;
        self.lock_history.fill(0);
        self.born = 0;
        self.last_direction = [1., 0., 0.];
        self.last_position = None;
        self.last_screen = false;
        self.previous_screens.fill(false);
        self.screen_input = None;
        self.directions.fill([1., 0., 0.]);
    }
    fn track_direction(&mut self, state: State) {
        let position = if state.valid & 4 != 0 {
            state.position
        } else {
            self.description.position
        };
        let screen = self.automatic && state.valid & 128 != 0 && state.screen_reference != 0;
        if self.last_position == Some((position, screen)) {
            return;
        }
        self.last_position = Some((position, screen));
        let vector = [
            f64::from(position[1]),
            -f64::from(position[0]),
            f64::from(position[2]),
        ];
        let length = crate::geometry::norm(vector);
        if length > 1e-15 {
            self.last_direction = crate::geometry::scale(vector, 1. / length);
            self.last_screen = screen;
        }
    }
    fn spatial_state(&self, mut state: State) -> State {
        if self.automatic {
            return state;
        }
        if state.valid & 128 != 0
            && state.screen_reference != 0
            && self.description.screens.enabled != 0
        {
            let position = if state.valid & 4 != 0 {
                state.position
            } else {
                self.description.position
            };
            state.position = if self.screen_input == Some(position) {
                self.screen_position
            } else {
                self.screen.position(position)
            };
            state.valid |= 4;
        }
        state
    }
    fn input_state(&mut self, sample: u64) -> State {
        let mut state = self.control.at(sample);
        let live = self.live.at(sample);
        state.gain *= live.gain;
        for i in 0..3 {
            state.extent[i] *= live.extent[i];
        }
        state.diffuse = (state.diffuse * live.diffuse).clamp(0., 1.);
        state.divergence = (state.divergence * live.divergence).clamp(0., 1.);
        if live.valid & 256 != 0 {
            state.head_locked = live.head_locked;
        }
        let authored = if state.valid & 4 != 0 {
            state.position
        } else {
            self.description.position
        };
        let mapped = !self.automatic
            && state.valid & 128 != 0
            && state.screen_reference != 0
            && self.description.screens.enabled != 0;
        state = self.spatial_state(state);
        if mapped {
            self.screen_input = Some(authored);
            self.screen_position = state.position;
        }
        self.track_direction(state);
        state
    }
    fn input_span(
        &mut self,
        input: Option<&[f32]>,
        sample: u64,
        offset: usize,
        scene: bool,
        snapshots: &[bool],
    ) -> Result<()> {
        // The caller ends spans at every command and canonical block boundary.
        // Stable controls and screen geometry can be combined once; active
        // ramps still evaluate at every sample exactly as before. States are
        // kept at the session's update points and at this source's own.
        if self.control.is_settled(sample) && self.live.is_settled(sample) {
            let state = self.input_state(sample);
            for (i, snapshot) in snapshots.iter().copied().enumerate() {
                self.input_with_state(
                    input.map_or(0., |v| v[i]),
                    &state,
                    sample + i as u64,
                    offset + i,
                    scene,
                    snapshot || self.marks[offset + i],
                )?;
            }
        } else {
            for (i, snapshot) in snapshots.iter().copied().enumerate() {
                let state = self.input_state(sample + i as u64);
                self.input_with_state(
                    input.map_or(0., |v| v[i]),
                    &state,
                    sample + i as u64,
                    offset + i,
                    scene,
                    snapshot || self.marks[offset + i],
                )?;
            }
        }
        Ok(())
    }
    #[cfg(feature = "room-gpu-experiment")]
    fn input_span_gpu(
        &mut self,
        input: Option<&[f32]>,
        sample: u64,
        offset: usize,
        scene: bool,
        snapshots: &[bool],
        compact: bool,
    ) -> Result<()> {
        if !self.control.only_position_ramping(sample) || !self.live.is_settled(sample) {
            return self.input_span(input, sample, offset, scene, snapshots);
        }
        // All non-position fields remain constant until the next command;
        // each position still uses the original absolute-sample f64 expression.
        let base = self.input_state(sample);
        let mapped = !self.automatic
            && base.valid & 128 != 0
            && base.screen_reference != 0
            && self.description.screens.enabled != 0;
        if compact && !mapped {
            return self.input_span_compact(input, sample, offset, scene, snapshots, base);
        }
        for (i, snapshot) in snapshots.iter().copied().enumerate() {
            let mut state = base;
            if i != 0 {
                let (position, valid) = self.control.position_at(sample + i as u64);
                state.position = position;
                state.valid = (state.valid & !4) | valid;
                let authored = if valid != 0 {
                    position
                } else {
                    self.description.position
                };
                let mapped = !self.automatic
                    && state.valid & 128 != 0
                    && state.screen_reference != 0
                    && self.description.screens.enabled != 0;
                state = self.spatial_state(state);
                if mapped {
                    self.screen_input = Some(authored);
                    self.screen_position = state.position;
                }
                // Keep every-sample tracking, including the previous direction
                // retained through the origin and screen-mapping boundaries.
                self.track_direction(state);
            }
            self.input_with_state(
                input.map_or(0., |v| v[i]),
                &state,
                sample + i as u64,
                offset + i,
                scene,
                snapshot || self.marks[offset + i],
            )?;
        }
        Ok(())
    }
    #[cfg(feature = "room-gpu-experiment")]
    fn position_state(&self, mut base: State, sample: u64) -> State {
        let (position, valid) = self.control.position_at(sample);
        base.position = position;
        base.valid = (base.valid & !4) | valid;
        base
    }
    #[cfg(feature = "room-gpu-experiment")]
    fn track_compact_position(&mut self, base: State, begin: u64, end: u64) -> State {
        let state = self.position_state(base, end);
        let position = if state.valid & 4 != 0 {
            state.position
        } else {
            self.description.position
        };
        let length = crate::geometry::norm(position.map(f64::from));
        if length <= 1e-15 {
            // Origin fallback depends on the latest nonzero sample, not on the
            // latest metadata snapshot. Search only the skipped part of this
            // span, using the same f64 evaluation and f32 rounding as Control.
            for sample in (begin..end).rev() {
                let previous = self.position_state(base, sample);
                let p = if previous.valid & 4 != 0 {
                    previous.position
                } else {
                    self.description.position
                };
                if crate::geometry::norm(p.map(f64::from)) > 1e-15 {
                    self.track_direction(previous);
                    break;
                }
            }
        }
        self.track_direction(state);
        state
    }
    #[cfg(feature = "room-gpu-experiment")]
    fn input_span_compact(
        &mut self,
        input: Option<&[f32]>,
        sample: u64,
        offset: usize,
        scene: bool,
        snapshots: &[bool],
        base: State,
    ) -> Result<()> {
        let mut tracked = 0;
        for (i, snapshot) in snapshots.iter().copied().enumerate() {
            let snapshot = snapshot || self.marks[offset + i];
            let state = if snapshot && i != 0 {
                let state = self.track_compact_position(
                    base,
                    sample + tracked as u64 + 1,
                    sample + i as u64,
                );
                tracked = i;
                state
            } else {
                base
            };
            // Non-position fields are constant, so every sample retains its
            // original diffuse, gain and head-lock history/audio operations.
            self.input_with_state(
                input.map_or(0., |v| v[i]),
                &state,
                sample + i as u64,
                offset + i,
                scene,
                snapshot,
            )?;
        }
        if let Some(last) = snapshots
            .len()
            .checked_sub(1)
            .filter(|last| *last > tracked)
        {
            self.track_compact_position(base, sample + tracked as u64 + 1, sample + last as u64);
        }
        Ok(())
    }
    fn speaker_for_state(&self, state: &State) -> Option<Speaker> {
        if !self.automatic {
            return None;
        }
        let speaker = self.description.speaker?;
        if self.description.role == 2 {
            return Some(speaker);
        }
        let authored = if state.valid & 4 != 0 {
            state.position
        } else {
            self.description.position
        };
        (state.channel_lock == 0
            && state.screen_reference == 0
            && same_position(speaker.position(authored), speaker.nominal))
        .then_some(speaker)
    }

    #[inline]
    fn input_with_state(
        &mut self,
        value: f32,
        state: &State,
        sample: u64,
        offset: usize,
        scene: bool,
        snapshot: bool,
    ) -> Result<()> {
        if snapshot {
            if self.quality.is_deferred() {
                self.moving[offset] =
                    self.control.geometry_ramping(sample) || self.live.geometry_ramping(sample);
                // Screen mapping synthesizes a valid effective position. Keep
                // authored validity so a clear at a ramp deadline still forces
                // an immediate reflection update while another field ramps.
                let discrete = (
                    self.control.at(sample).valid & control::GEOMETRY_FIELDS,
                    [
                        state.channel_lock,
                        state.screen_reference,
                        state.head_locked,
                        state.has_max_distance,
                    ],
                );
                self.hard[offset] |= self.discrete != Some(discrete);
                self.discrete = Some(discrete);
            }
            self.states[offset] = *state;
            self.directions[offset] = self.last_direction;
            self.previous_screens[offset] = self.last_screen;
        }
        self.feeds[offset] = self.speaker_for_state(state).map(|speaker| speaker.feed);
        let gain = if state.active != 0 { state.gain } else { 0. };
        let value = if self.description.role == 2 {
            value * gain
        } else {
            let mut delayed = [0.];
            self.diffuse.process(&[value], &mut delayed)?;
            let d = state.diffuse.clamp(0., 1.);
            if scene {
                gain * (value * (1. - d) + delayed[0] * d)
            } else {
                gain * (value * (1. - d).sqrt() + delayed[0] * d.sqrt())
            }
        };
        if !value.is_finite() {
            return Err(Error::InvalidArgument("Room source gain overflow"));
        }
        let target = if state.head_locked != 0 && self.description.role != 2 {
            1.
        } else {
            0.
        };
        if !self.lock_initialized {
            self.lock_initialized = true;
            self.lock_history.fill(target as u8);
            self.lock_sum = target as usize * self.lock_history.len();
        }
        let weight = self.lock_sum as f32 / self.lock_history.len() as f32;
        self.world[offset] = value * (1. - weight);
        self.head[offset] = value * weight;
        self.lock_sum -= usize::from(self.lock_history[self.lock_position]);
        self.lock_history[self.lock_position] = target as u8;
        self.lock_sum += target as usize;
        self.lock_position += 1;
        if self.lock_position == self.lock_history.len() {
            self.lock_position = 0;
        }
        Ok(())
    }
}

struct Voice {
    emitter: Emitter,
    shape: Option<Shape>,
    until: u64,
    constrained: bool,
    work: ResponseWork,
    samples: [WeightedPosition; MAX_SAMPLES],
    direct: [f32; BLOCK * 2],
    early: [f32; BLOCK * 2],
    send: Vec<f32>,
}

impl Voice {
    fn new(room: &Arc<PreparedRoom>, position: Position) -> Result<Self> {
        Ok(Self {
            emitter: Emitter::new(room.clone(), position)?,
            shape: None,
            until: 0,
            constrained: false,
            work: ResponseWork::new(room)?,
            samples: [WeightedPosition::default(); MAX_SAMPLES],
            direct: [0.; BLOCK * 2],
            early: [0.; BLOCK * 2],
            send: vec![0.; BLOCK * room.field_inputs],
        })
    }

    fn reset(&mut self) {
        self.emitter.reset();
        self.shape = None;
        self.until = 0;
        self.constrained = false;
    }

    // Explicit state and prepared scratch avoid allocations in the processing path.
    #[allow(clippy::too_many_arguments)]
    fn render(
        &mut self,
        room: &PreparedRoom,
        slot: &VoiceInput,
        marks: &[bool; BLOCK],
        poses: &[[f32; 3]; BLOCK],
        wet_gain: &[f32; BLOCK],
        start: u64,
        metres: f64,
        scene: bool,
        spread: bool,
        excitation: bool,
        prepare_filters: bool,
    ) -> Result<()> {
        self.direct.fill(0.);
        self.early.fill(0.);
        self.send.fill(0.);
        #[cfg(feature = "room-gpu-experiment")]
        if let Some(gpu) = &mut self.emitter.gpu {
            gpu.begin();
        }
        if slot.description.role == 2 {
            return Ok(());
        }
        let memory = room.eq.taps - 1 + (room.short_taps - 1).max(room.send_taps - 1);
        if excitation && slot.world.iter().any(|v| *v != 0.) {
            if start >= self.until {
                self.emitter.reset_for_source(slot.description.id, start);
                self.shape = None;
            }
            self.until = start + BLOCK as u64 + memory as u64;
        }
        if start >= self.until {
            return Ok(());
        }
        let silence = [0.; BLOCK];
        self.emitter.begin_branches(
            if excitation { &slot.world } else { &silence },
            wet_gain,
            excitation,
        )?;
        // Update points: the session's (block start, pose changes, source set
        // and end of input) and this source's own events. Another source's
        // events never resample this source's ramp (ADR 0019).
        let marked = |i: usize| marks[i] || slot.marks[i];
        let mut end = (0..BLOCK).find(|i| marked(*i)).unwrap_or(BLOCK);
        while end < BLOCK {
            let begin = end;
            end = (begin + 1..BLOCK).find(|i| marked(*i)).unwrap_or(BLOCK);
            if start + (begin as u64) < slot.born {
                continue;
            }
            let _profile = super::profile::Guard::new(super::profile::Stage::VoiceSegment);
            let shape = Shape::from_state(
                slot.states[begin],
                slot.description.position,
                slot.description.role,
                spread,
            );
            let shape = if metres == 0. {
                let state = slot.states[begin];
                shape.map_room(
                    &room.profile,
                    slot.directions[begin],
                    &slot.screen,
                    state.valid & 128 != 0 && state.screen_reference != 0,
                    slot.previous_screens[begin],
                )
            } else {
                shape
            };
            let moved = self.shape != Some(shape);
            let position = shape.primary(&room.profile, metres, slot.directions[begin])?;
            let n = shape.samples(
                &room.profile,
                metres,
                slot.directions[begin],
                scene,
                &mut self.samples,
            )?;
            if prepare_filters {
                let defer = room.quality.is_deferred()
                    && slot.moving[begin]
                    && !slot.hard[begin]
                    && !room.quality.reflection_due(
                        start + begin as u64,
                        slot.description.id,
                        room.profile.sample_rate,
                    );
                let defer_pose = room.quality.is_deferred()
                    && !slot.hard[begin]
                    && !room.quality.reflection_pose_due(
                        start + begin as u64,
                        slot.description.id,
                        room.profile.sample_rate,
                    );
                self.emitter.update_sources_with_pose_budget(
                    position,
                    &self.samples[..n],
                    poses[begin],
                    moved,
                    true,
                    defer,
                    defer_pose,
                    &mut self.work,
                )?;
            }
            self.shape = Some(shape);
            self.constrained = position.constrained;
            self.emitter.render_range(
                begin,
                end - begin,
                &mut self.direct,
                &mut self.early,
                &mut self.send,
            )?;
        }
        Ok(())
    }
}

struct VoiceInput {
    gains: Gains,
    screen: super::screen::Mapping,
    previous_screens: [bool; BLOCK],
    description: RoomDescription,
    born: u64,
    marks: [bool; BLOCK],
    moving: [bool; BLOCK],
    hard: [bool; BLOCK],
    states: [State; BLOCK],
    directions: [[f64; 3]; BLOCK],
    world: [f32; BLOCK],
}
impl Default for VoiceInput {
    fn default() -> Self {
        Self {
            gains: Gains::default(),
            screen: super::screen::Mapping::default(),
            previous_screens: [false; BLOCK],
            description: RoomDescription::default(),
            born: 0,
            marks: [false; BLOCK],
            moving: [false; BLOCK],
            hard: [false; BLOCK],
            states: [State::default(); BLOCK],
            directions: [[1., 0., 0.]; BLOCK],
            world: [0.; BLOCK],
        }
    }
}
#[derive(Clone, Copy)]
struct VoiceBlock {
    marks: [bool; BLOCK],
    poses: [[f32; 3]; BLOCK],
    wet_gain: [f32; BLOCK],
    start: u64,
    metres: f64,
    scene: bool,
    spread: bool,
    excitation: bool,
    prepare_filters: bool,
    sources: usize,
}
struct Voices {
    #[cfg(feature = "room-gpu-experiment")]
    voice_chunk: usize,
    #[cfg(feature = "room-gpu-experiment")]
    gpu: Option<Box<dyn super::gpu_experiment::Backend>>,
    #[cfg(feature = "room-gpu-experiment")]
    gpu_output: Vec<f32>,
    room: Arc<PreparedRoom>,
    voices: Vec<Voice>,
    inputs: Vec<VoiceInput>,
    calibrated_lfe: Option<[f32; BLOCK]>,
    spatial_lfe: Vec<Subwoofer>,
    block: Option<VoiceBlock>,
}

/// Fixed physical speaker. Its electrical and acoustic tails belong to the room,
/// so changing the source set cannot move a queued sample to another speaker.
struct Subwoofer {
    samples: [f32; BLOCK],
    trim: Trim,
    delay: FeedDelay,
    filter: Long,
    started: bool,
    input: VoiceInput,
    voice: Voice,
}
impl Subwoofer {
    fn new(room: &Arc<PreparedRoom>, spec: &SpatialLfe, filter: &Arc<LongFilters>) -> Result<Self> {
        let position = geometry::position(&room.profile, spec.position, 1., [1., 0., 0.])?;
        Ok(Self {
            samples: [0.; BLOCK],
            trim: spec.trim,
            delay: FeedDelay::new(spec.trim.delay),
            filter: Long::new(filter.clone())?,
            started: false,
            input: VoiceInput {
                description: RoomDescription {
                    role: 1,
                    position: spec.position,
                    ..Default::default()
                },
                states: [State {
                    position: spec.position,
                    ..State::default()
                }; BLOCK],
                ..Default::default()
            },
            voice: Voice::new(room, position)?,
        })
    }
    fn render(&mut self, room: &PreparedRoom, block: &VoiceBlock) -> Result<()> {
        if !self.started {
            return Ok(());
        }
        for sample in &mut self.samples {
            *sample = self.delay.next(*sample, Some(self.trim));
        }
        self.filter.process(&self.samples, &mut self.input.world)?;
        // The calibration stores the measured position in metres.
        render_voice(
            &mut self.voice,
            room,
            &self.input,
            &VoiceBlock {
                metres: 1.,
                ..*block
            },
        )
    }
    fn reset(&mut self) {
        self.delay.reset();
        self.filter.reset();
        self.voice.reset();
        self.samples.fill(0.);
        self.started = false;
    }
}
fn render_voice(
    voice: &mut Voice,
    room: &PreparedRoom,
    slot: &VoiceInput,
    block: &VoiceBlock,
) -> Result<()> {
    let _profile = super::profile::Guard::new(super::profile::Stage::VoiceRender);
    voice.render(
        room,
        slot,
        &block.marks,
        &block.poses,
        &block.wet_gain,
        block.start,
        block.metres,
        block.scene,
        block.spread,
        block.excitation,
        block.prepare_filters,
    )
}
impl Voices {
    fn render_subwoofers(&mut self, block: &VoiceBlock) -> Result<()> {
        for sub in &mut self.spatial_lfe {
            sub.render(&self.room, block)?;
        }
        Ok(())
    }
    fn render(&mut self) -> Result<()> {
        let block = self
            .block
            .ok_or(Error::InvalidArgument("Missing room block"))?;
        self.render_subwoofers(&block)?;
        let room = &self.room;
        let render =
            |(voice, slot): (&mut Voice, &VoiceInput)| render_voice(voice, room, slot, &block);
        #[cfg(feature = "room-gpu-experiment")]
        if self.voice_chunk != 0 && block.sources >= 4 {
            self.voices[..block.sources]
                .par_chunks_mut(self.voice_chunk)
                .zip(self.inputs[..block.sources].par_chunks(self.voice_chunk))
                .try_for_each(|(voices, inputs)| {
                    voices.iter_mut().zip(inputs).try_for_each(render)
                })?;
            return self.submit_gpu();
        }
        let result = if block.sources >= 4 {
            self.voices[..block.sources]
                .par_iter_mut()
                .zip(self.inputs[..block.sources].par_iter())
                .try_for_each(render)
        } else {
            self.voices[..block.sources]
                .iter_mut()
                .zip(&self.inputs[..block.sources])
                .try_for_each(render)
        };
        result?;
        #[cfg(feature = "room-gpu-experiment")]
        self.submit_gpu()?;
        Ok(())
    }
    #[cfg(feature = "room-gpu-experiment")]
    fn submit_gpu(&mut self) -> Result<()> {
        let Some(backend) = &mut self.gpu else {
            return Ok(());
        };
        let _profile = super::profile::Guard::new(super::profile::Stage::GpuSubmit);
        let count = self.block.unwrap().sources;
        backend.begin(count)?;
        for (index, voice) in self.voices[..count].iter().enumerate() {
            backend.voice(index, &voice.emitter.gpu.as_ref().unwrap().frame)?;
        }
        backend.submit()
    }
    #[cfg(feature = "room-gpu-experiment")]
    fn complete_gpu(&mut self) -> Result<()> {
        let Some(backend) = &mut self.gpu else {
            return Ok(());
        };
        let _profile = super::profile::Guard::new(super::profile::Stage::GpuWait);
        let count = self.block.unwrap().sources;
        backend.finish(&mut self.gpu_output[..count * 4 * BLOCK])?;
        for (index, voice) in self.voices[..count].iter_mut().enumerate() {
            voice
                .direct
                .copy_from_slice(&self.gpu_output[index * 4 * BLOCK..(index * 4 + 2) * BLOCK]);
            voice.early.copy_from_slice(
                &self.gpu_output[(index * 4 + 2) * BLOCK..(index + 1) * 4 * BLOCK],
            );
        }
        Ok(())
    }
}
impl super::workers::Work for Mutex<Voices> {
    fn run(&self) -> Result<()> {
        self.lock().unwrap().render()
    }
}

// During a room transition, process the same source in both rooms on the same
// worker before moving to another source. Its exact HRIR query cache stays hot;
// audio reduction still happens later in the fixed source-ID order.
struct BlockJob {
    current: Arc<Mutex<Voices>>,
    incoming: Option<Arc<Mutex<Voices>>>,
    current_output: Arc<Mutex<InstanceOutput>>,
    incoming_output: Option<Arc<Mutex<InstanceOutput>>>,
    start: u64,
    order: [usize; MAX_SOURCES],
    sources: usize,
    draining: bool,
    drain_remaining: usize,
    old_gain: [f32; BLOCK],
    new_gain: [f32; BLOCK],
    marks: [bool; BLOCK],
    poses: [[f32; 3]; BLOCK],
    late_decoder: WorldTail,
    late_output: [f32; BLOCK * 2],
    output: [f32; BLOCK * 2],
}
impl BlockJob {
    fn render(&mut self) -> Result<()> {
        #[cfg(feature = "room-gpu-experiment")]
        {
            let enabled = self.current.lock().unwrap().gpu.is_some()
                || self
                    .incoming
                    .as_ref()
                    .is_some_and(|v| v.lock().unwrap().gpu.is_some());
            if enabled {
                return self.render_gpu_block();
            }
        }
        self.render_voices()?;
        let mut current = self.current_output.lock().unwrap();
        current.finish(&self.current.lock().unwrap(), &self.order[..self.sources])?;
        let mut incoming = self.incoming_output.as_ref().map(|v| v.lock().unwrap());
        if let (Some(output), Some(voices)) = (&mut incoming, &self.incoming) {
            output.finish(&voices.lock().unwrap(), &self.order[..self.sources])?;
        }
        for i in 0..BLOCK {
            for ear in 0..2 {
                let at = ear * BLOCK + i;
                let tail_gain = if self.draining && i >= self.drain_remaining {
                    0.
                } else {
                    1.
                };
                let mut sample =
                    current.direct[at] * self.old_gain[i] + current.wet[at] * tail_gain;
                if let Some(incoming) = &incoming {
                    sample += incoming.direct[at] * self.new_gain[i] + incoming.wet[at];
                }
                self.output[2 * i + ear] = sample;
            }
        }
        // Both room fields and the head-pose decoder share one direction pass.
        // Source geometry marks do not split it; only pose changes retarget.
        let current_frames = if self.draining {
            self.drain_remaining.min(BLOCK)
        } else {
            BLOCK
        };
        self.late_decoder.render_world_at(
            self.start,
            &current.field,
            current_frames,
            incoming.as_deref().map(|v| &v.field),
            &self.marks,
            &self.poses,
            &mut self.late_output,
        )?;
        for i in 0..BLOCK {
            for ear in 0..2 {
                self.output[2 * i + ear] += self.late_output[ear * BLOCK + i];
            }
        }
        Ok(())
    }
    fn render_voices(&mut self) -> Result<()> {
        let _profile = super::profile::Guard::new(super::profile::Stage::VoiceBatch);
        let mut current = self.current.lock().unwrap();
        let Some(incoming) = &self.incoming else {
            return current.render();
        };
        let mut incoming = incoming.lock().unwrap();
        let a = current
            .block
            .ok_or(Error::InvalidArgument("Missing paired room block"))?;
        let b = incoming
            .block
            .ok_or(Error::InvalidArgument("Missing paired room block"))?;
        if a.sources != b.sources {
            return Err(Error::InvalidArgument(
                "Mismatched paired room source counts",
            ));
        }
        current.render_subwoofers(&a)?;
        incoming.render_subwoofers(&b)?;
        let Voices {
            room: room_a,
            voices: voices_a,
            inputs: inputs_a,
            ..
        } = &mut *current;
        let Voices {
            room: room_b,
            voices: voices_b,
            inputs: inputs_b,
            ..
        } = &mut *incoming;
        let room_a = &**room_a;
        let room_b = &**room_b;
        let render = |(((voice_a, voice_b), input_a), input_b): (
            ((&mut Voice, &mut Voice), &VoiceInput),
            &VoiceInput,
        )| {
            render_voice(voice_a, room_a, input_a, &a)?;
            render_voice(voice_b, room_b, input_b, &b)
        };
        let result = if a.sources >= 4 {
            voices_a[..a.sources]
                .par_iter_mut()
                .zip(voices_b[..a.sources].par_iter_mut())
                .zip(inputs_a[..a.sources].par_iter())
                .zip(inputs_b[..a.sources].par_iter())
                .try_for_each(render)
        } else {
            voices_a[..a.sources]
                .iter_mut()
                .zip(voices_b[..a.sources].iter_mut())
                .zip(&inputs_a[..a.sources])
                .zip(&inputs_b[..a.sources])
                .try_for_each(render)
        };
        result?;
        #[cfg(feature = "room-gpu-experiment")]
        {
            current.submit_gpu()?;
            incoming.submit_gpu()?;
        }
        Ok(())
    }
    #[cfg(feature = "room-gpu-experiment")]
    fn render_gpu_block(&mut self) -> Result<()> {
        self.render_voices()?;
        let mut current = self.current_output.lock().unwrap();
        current.gpu_field(&self.current.lock().unwrap(), &self.order[..self.sources])?;
        let mut incoming = self.incoming_output.as_ref().map(|v| v.lock().unwrap());
        if let (Some(output), Some(voices)) = (&mut incoming, &self.incoming) {
            output.gpu_field(&voices.lock().unwrap(), &self.order[..self.sources])?;
        }
        let current_frames = if self.draining {
            self.drain_remaining.min(BLOCK)
        } else {
            BLOCK
        };
        // Independent field/decoder work overlaps the submitted GPU batch. The
        // final per-sample addition order is identical to the ordinary path.
        self.late_decoder.render_world_at(
            self.start,
            &current.field,
            current_frames,
            incoming.as_deref().map(|v| &v.field),
            &self.marks,
            &self.poses,
            &mut self.late_output,
        )?;
        self.current.lock().unwrap().complete_gpu()?;
        current.gpu_short(&self.current.lock().unwrap(), &self.order[..self.sources]);
        if let (Some(output), Some(voices)) = (&mut incoming, &self.incoming) {
            voices.lock().unwrap().complete_gpu()?;
            output.gpu_short(&voices.lock().unwrap(), &self.order[..self.sources]);
        }
        for i in 0..BLOCK {
            for ear in 0..2 {
                let at = ear * BLOCK + i;
                let tail_gain = if self.draining && i >= self.drain_remaining {
                    0.
                } else {
                    1.
                };
                let mut value = current.direct[at] * self.old_gain[i] + current.wet[at] * tail_gain;
                if let Some(next) = &incoming {
                    value += next.direct[at] * self.new_gain[i] + next.wet[at];
                }
                self.output[2 * i + ear] = value;
            }
        }
        for i in 0..BLOCK {
            for ear in 0..2 {
                self.output[2 * i + ear] += self.late_output[ear * BLOCK + i];
            }
        }
        Ok(())
    }
}
impl super::workers::Work for Mutex<BlockJob> {
    fn run(&self) -> Result<()> {
        self.lock().unwrap().render()
    }
}

struct InstanceOutput {
    field: WorldTail,
    lfe: Long,
    send: Vec<f32>,
    lfe_input: [f32; BLOCK],
    lfe_output: [f32; BLOCK],
    direct: [f32; 2 * BLOCK],
    wet: [f32; 2 * BLOCK],
}
/// Keep the unity path bit-identical, including the source-ID addition order.
fn add_scaled(output: &mut [f32], input: &[f32], gain: f32) {
    debug_assert_eq!(output.len(), input.len());
    if gain == 1. {
        for (out, v) in output.iter_mut().zip(input) {
            *out += v;
        }
    } else if gain != 0. {
        for (out, v) in output.iter_mut().zip(input) {
            *out += v * gain;
        }
    }
}
impl InstanceOutput {
    fn add_send(&mut self, room: &PreparedRoom, voice: &Voice, gains: Gains) {
        let (late, scatter) = self.send.split_at_mut(voice.send.len());
        add_scaled(late, &voice.send, gains.late);
        if !scatter.is_empty() {
            add_scaled(scatter, &voice.send, room.scatter_send_gain(gains));
        }
    }
    fn add_subwoofer_sends(&mut self, group: &Voices) {
        for sub in group.spatial_lfe.iter().filter(|s| s.started) {
            self.add_send(&group.room, &sub.voice, Gains::default());
        }
    }
    fn add_subwoofer_short(&mut self, group: &Voices) {
        for sub in group.spatial_lfe.iter().filter(|s| s.started) {
            for i in 0..2 * BLOCK {
                self.direct[i] += sub.voice.direct[i];
                self.wet[i] += sub.voice.early[i];
            }
        }
    }
    fn process_lfe(&mut self, group: &Voices, block: &VoiceBlock) -> Result<()> {
        if block.excitation
            && let Some(filtered) = &group.calibrated_lfe
        {
            for (i, input) in self.lfe_input.iter_mut().enumerate() {
                *input += filtered[i] * block.wet_gain[i];
            }
        }
        self.lfe.process(&self.lfe_input, &mut self.lfe_output)
    }
    #[cfg(feature = "room-gpu-experiment")]
    fn gpu_field(&mut self, group: &Voices, order: &[usize]) -> Result<()> {
        let block = group
            .block
            .ok_or(Error::InvalidArgument("Missing GPU room block"))?;
        self.send.fill(0.);
        self.lfe_input.fill(0.);
        for index in order {
            let slot = &group.inputs[*index];
            if slot.description.role == 2 {
                if block.excitation {
                    for i in 0..BLOCK {
                        self.lfe_input[i] += slot.world[i] * block.wet_gain[i];
                    }
                }
            } else {
                self.add_send(&group.room, &group.voices[*index], slot.gains);
            }
        }
        self.add_subwoofer_sends(group);
        self.field.begin_field_at(block.start, &self.send)?;
        self.process_lfe(group, &block)
    }
    #[cfg(feature = "room-gpu-experiment")]
    fn gpu_short(&mut self, group: &Voices, order: &[usize]) {
        self.direct.fill(0.);
        self.wet.fill(0.);
        for index in order {
            if group.inputs[*index].description.role == 2 {
                continue;
            }
            let voice = &group.voices[*index];
            add_scaled(&mut self.direct, &voice.direct, 1.);
            add_scaled(
                &mut self.wet,
                &voice.early,
                group.inputs[*index].gains.early,
            );
        }
        self.add_subwoofer_short(group);
        for i in 0..BLOCK {
            for ear in 0..2 {
                self.wet[ear * BLOCK + i] += self.lfe_output[i];
            }
        }
    }
    fn finish(&mut self, group: &Voices, order: &[usize]) -> Result<()> {
        let block = group
            .block
            .ok_or(Error::InvalidArgument("Missing room reduction block"))?;
        let wet_gain = &block.wet_gain;
        let excitation = block.excitation;
        self.direct.fill(0.);
        self.wet.fill(0.);
        self.send.fill(0.);
        self.lfe_input.fill(0.);
        let binaural_early = group.room.early_channels() == 2;
        let profile = super::profile::Guard::new(super::profile::Stage::SourceReduction);
        // Parallel work never reduces audio. Preserve the fixed source-ID order.
        for index in order {
            let slot = &group.inputs[*index];
            if slot.description.role == 2 {
                if excitation {
                    for (i, gain) in wet_gain.iter().enumerate() {
                        self.lfe_input[i] += slot.world[i] * gain;
                    }
                }
            } else {
                let voice = &group.voices[*index];
                self.add_send(&group.room, voice, slot.gains);
                add_scaled(&mut self.direct, &voice.direct, 1.);
                if binaural_early {
                    add_scaled(&mut self.wet, &voice.early, slot.gains.early);
                }
            }
        }
        drop(profile);
        self.add_subwoofer_sends(group);
        self.add_subwoofer_short(group);
        self.field.begin_field_at(block.start, &self.send)?;
        self.process_lfe(group, &block)?;
        for i in 0..BLOCK {
            for ear in 0..2 {
                let at = ear * BLOCK + i;
                self.wet[at] += self.lfe_output[i];
            }
        }
        Ok(())
    }
}

/// Per-room electrical history. Old and incoming rooms advance independently
/// through warmup and fading. Feed assignments are sampled at emission time.
struct SpeakerInputs {
    delays: Vec<FeedDelay>,
    filter: Long,
    started: bool,
    fade_frames: usize,
}
impl SpeakerInputs {
    fn process(
        &mut self,
        calibration: &Calibration,
        slots: &[Slot],
        order: &[usize],
        group: &mut Voices,
        start: u64,
        scene: bool,
    ) -> Result<Option<[f32; BLOCK]>> {
        let mut bass = [0.; BLOCK];
        for &index in order {
            let slot = &slots[index];
            if slot.description.role == 0 {
                continue;
            }
            let delay = &mut self.delays[index];
            let moving_speaker = scene && slot.description.role == 1;
            let speaker = slot
                .description
                .speaker
                .filter(|s| calibration.trim(s.feed).is_some());
            if delay.is_empty()
                && !(moving_speaker && speaker.is_some())
                && !slot
                    .feeds
                    .iter()
                    .flatten()
                    .any(|&f| calibration.trim(f).is_some())
            {
                continue;
            }
            let input = &mut group.inputs[index];
            if let Some(speaker) = speaker
                && speaker.source_nominal.is_some()
            {
                for (state, feed) in input.states.iter_mut().zip(slot.feeds.iter()) {
                    if *feed == Some(speaker.feed) {
                        let authored = if state.valid & 4 != 0 {
                            state.position
                        } else {
                            slot.description.position
                        };
                        state.position = speaker.position(authored);
                        state.valid |= 4;
                    }
                }
            }
            if moving_speaker {
                let first = slot.born.saturating_sub(start).min(BLOCK as u64) as usize;
                for (sample, feed) in input.world[first..].iter_mut().zip(&slot.feeds[first..]) {
                    let trim = feed.and_then(|f| calibration.trim(f));
                    *sample = delay.next_scene_speaker(*sample, trim, self.fade_frames);
                }
                continue;
            }
            let lfe = slot.description.role == 2;
            for (i, sample) in input.world.iter_mut().enumerate() {
                let feed = slot.feeds[i];
                if lfe
                    && let Some(sub) = feed
                        .and_then(Feed::dual_lfe)
                        .and_then(|side| group.spatial_lfe.get_mut(side))
                {
                    sub.samples[i] += std::mem::take(sample);
                    sub.started = true;
                    // Drain any front-reference emission queued under a previous topology.
                    bass[i] += delay.next(0., None);
                    continue;
                }
                let trim = feed.and_then(|f| calibration.trim(f));
                let due = delay.next(*sample, trim);
                if trim.is_some() {
                    *sample = 0.;
                }
                if lfe {
                    bass[i] += due;
                    self.started |= trim.is_some();
                } else {
                    *sample += due;
                }
            }
        }
        if !self.started {
            return Ok(None);
        }
        let mut out = [0.; BLOCK];
        self.filter.process(&bass, &mut out)?;
        Ok(Some(out))
    }
}

pub struct Instance {
    pub prepared: Arc<PreparedSet>,
    speakers: Option<SpeakerInputs>,
    group: Arc<Mutex<Voices>>,
    output: Arc<Mutex<InstanceOutput>>,
}
impl Instance {
    fn query_caches(&mut self, slots: Option<&[Slot]>) {
        let mut group = self.group.lock().unwrap();
        for (index, voice) in group.voices.iter_mut().enumerate() {
            voice.work.query_cache = slots
                .and_then(|slots| slots.get(index))
                .map(|s| s.query_cache.clone());
        }
    }
    pub fn new(prepared: Arc<PreparedSet>, capacity: usize) -> Result<Self> {
        if capacity > MAX_SOURCES {
            return Err(Error::InvalidArgument("Room source capacity exceeded"));
        }
        let mut spatial_lfe = Vec::new();
        if let Some(pair) = prepared
            .room
            .profile
            .calibration
            .as_ref()
            .and_then(|c| c.spatial_lfe.as_ref())
        {
            for (sub, filter) in pair.iter().zip(&prepared.spatial_lfe) {
                spatial_lfe.push(Subwoofer::new(&prepared.room, sub, filter)?);
            }
        }
        let mut result = Self {
            group: Arc::new(Mutex::new(Voices {
                #[cfg(feature = "room-gpu-experiment")]
                voice_chunk: prepared.voice_chunk,
                #[cfg(feature = "room-gpu-experiment")]
                gpu: prepared
                    .gpu_factory
                    .as_ref()
                    .map(|f| f.create(prepared.room.clone()))
                    .transpose()?,
                #[cfg(feature = "room-gpu-experiment")]
                gpu_output: if prepared.gpu_factory.is_some() {
                    vec![0.; super::gpu_experiment::MAX_VOICES * 4 * BLOCK]
                } else {
                    Vec::new()
                },
                room: prepared.room.clone(),
                voices: Vec::with_capacity(capacity),
                inputs: Vec::with_capacity(capacity),
                calibrated_lfe: None,
                spatial_lfe,
                block: None,
            })),
            output: Arc::new(Mutex::new(InstanceOutput {
                field: WorldTail::new_field(prepared.room.clone())?,
                lfe: Long::new(prepared.lfe.clone())?,
                send: vec![0.; BLOCK * prepared.room.field_buses()],
                lfe_input: [0.; BLOCK],
                lfe_output: [0.; BLOCK],
                direct: [0.; 2 * BLOCK],
                wet: [0.; 2 * BLOCK],
            })),
            speakers: prepared
                .speaker_lfe
                .as_ref()
                .map(|f| -> Result<_> {
                    Ok(SpeakerInputs {
                        delays: Vec::with_capacity(capacity),
                        filter: Long::new(f.clone())?,
                        started: false,
                        fade_frames: super::filter_fade(prepared.room.profile.sample_rate),
                    })
                })
                .transpose()?,
            prepared,
        };
        #[cfg(feature = "room-gpu-experiment")]
        if let Some(factory) = &result.prepared.gpu_factory {
            result
                .output
                .lock()
                .unwrap()
                .field
                .enable_gpu_late(&**factory)?;
        }
        result.reserve(capacity)?;
        drop(result.output.lock().unwrap());
        Ok(result)
    }
    pub fn capacity(&self) -> usize {
        self.group.lock().unwrap().voices.len()
    }
    /// May allocate. Preparation/configuration only, never during processing.
    pub fn reserve(&mut self, count: usize) -> Result<()> {
        if count > MAX_SOURCES {
            return Err(Error::InvalidArgument("Room source capacity exceeded"));
        }
        let mut group = self.group.lock().unwrap();
        #[cfg(feature = "room-gpu-experiment")]
        if group.gpu.is_some() && count > super::gpu_experiment::MAX_VOICES {
            return Err(Error::Unsupported("GPU source capacity exceeded"));
        }
        while group.voices.len() < count {
            if let (Some(stage), Some(cal)) =
                (&mut self.speakers, &self.prepared.room.profile.calibration)
            {
                stage.delays.push(FeedDelay::new(cal.max_delay));
            }
            group.inputs.push(VoiceInput::default());
            let position =
                geometry::position(&self.prepared.room.profile, [0., 1., 0.], 1.5, [1., 0., 0.])?;
            group
                .voices
                .push(Voice::new(&self.prepared.room, position)?);
            #[cfg(feature = "room-gpu-experiment")]
            if group.gpu.is_some() {
                group.voices.last_mut().unwrap().emitter.enable_gpu()?;
                if self.prepared.eq_stagger {
                    let phase = ((group.voices.len() - 1) % 8) * BLOCK;
                    group.voices.last_mut().unwrap().emitter.stagger_eq(phase)?;
                }
            }
        }
        Ok(())
    }
    fn reset(&mut self) {
        if let Some(stage) = &mut self.speakers {
            stage.filter.reset();
            stage.started = false;
            for delay in &mut stage.delays {
                delay.reset();
            }
        }
        {
            let mut group = self.group.lock().unwrap();
            for voice in &mut group.voices {
                voice.reset();
            }
            for sub in &mut group.spatial_lfe {
                sub.reset();
            }
        }
        let mut output = self.output.lock().unwrap();
        output.field.reset();
        output.lfe.reset();
        output.direct.fill(0.);
        output.wet.fill(0.);
    }
    fn reset_voice(&mut self, index: usize) {
        if let Some(stage) = &mut self.speakers {
            stage.delays[index].reset();
        }
        let mut group = self.group.lock().unwrap();
        group.voices[index].reset();
    }
    // Explicit state and prepared scratch avoid allocations in the processing path.
    #[allow(clippy::too_many_arguments)]
    fn prepare_render(
        &mut self,
        slots: &[Slot],
        order: &[usize],
        marks: &[bool; BLOCK],
        poses: &[[f32; 3]; BLOCK],
        wet_gain: &[f32; BLOCK],
        start: u64,
        metres: f64,
        scene: bool,
        spread: bool,
        excitation: bool,
        prepare_filters: bool,
    ) -> Result<()> {
        {
            let mut group = self.group.lock().unwrap();
            for sub in &mut group.spatial_lfe {
                sub.samples.fill(0.);
            }
            for (input, slot) in group.inputs.iter_mut().zip(slots) {
                input.gains = self.prepared.room.source_levels.get(slot.description.id);
                input.description = slot.description;
                input.screen = slot.screen;
                input
                    .previous_screens
                    .copy_from_slice(&slot.previous_screens);
                input.born = slot.born;
                input.marks = slot.marks;
                if self.prepared.room.quality.is_deferred() {
                    input.moving = slot.moving;
                    input.hard = slot.hard;
                }
                input.states.copy_from_slice(&slot.states);
                input.directions.copy_from_slice(&slot.directions);
                input.world = slot.world;
            }
            if metres == 0.
                && let (Some(stage), Some(cal)) =
                    (&mut self.speakers, &self.prepared.room.profile.calibration)
            {
                group.calibrated_lfe =
                    stage.process(cal, slots, order, &mut group, start, scene)?;
            }
            group.block = Some(VoiceBlock {
                marks: *marks,
                poses: *poses,
                wet_gain: *wet_gain,
                start,
                metres,
                scene,
                spread,
                excitation,
                prepare_filters,
                sources: slots.len(),
            });
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct RoomInfo {
    pub input_frames: u64,
    pub latency_frames: u64,
    pub tail_frames: u64,
    pub material_guard_frames: u64,
    pub source_count: u32,
    pub source_capacity: u32,
    pub constrained_sources: u32,
    pub phase: u32,
    pub applied_request: u64,
    pub transition_sample: u64,
    pub pending_request: u64,
}

pub struct Session {
    current: Box<Instance>,
    paired: Arc<Mutex<BlockJob>>,
    incoming: Option<Box<Instance>>,
    pending: Option<(u64, Box<Instance>)>,
    retired: Option<Box<Instance>>,
    phase: u32,
    warm_remaining: usize,
    fade_done: usize,
    drain_remaining: usize,
    incoming_request: u64,
    requested_revision: u64,
    applied_request: u64,
    transition_sample: u64,
    slots: Vec<Slot>,
    active: Vec<usize>,
    order: Vec<usize>,
    clock: u64,
    fill: usize,
    fifo: [f32; BLOCK * 2],
    /// Update points for every source: block start, pose changes, the source
    /// set and end of input. Sources add their own events (`Slot::marks`).
    marks: [bool; BLOCK],
    /// The same without pose changes, for head-locked dry paths.
    geometry_marks: [bool; BLOCK],
    poses: [[f32; 3]; BLOCK],
    pose: [f32; 3],
    pose_changed: bool,
    metres: f64,
    scene: bool,
    spread: bool,
    head_work: ResponseWork,
    head_room: Arc<PreparedRoom>,
    head_samples: [WeightedPosition; MAX_SAMPLES],
    head_output: [f32; BLOCK * 2],
    ended: Option<u64>,
    end_tail: usize,
    speaker_layouts: u8,
}

impl Session {
    pub fn set_overrides(&mut self, overrides: &[RoomOverride]) -> Result<()> {
        if overrides.len() != self.active.len() {
            return Err(Error::InvalidArgument(
                "Invalid room live override count/state",
            ));
        }
        for value in overrides {
            value.state()?;
        }
        for (index, value) in self.active.iter().zip(overrides) {
            let target = value.state()?;
            let slot = &mut self.slots[*index];
            if target == slot.live_target {
                continue;
            }
            slot.marks[self.fill] = true;
            slot.hard[self.fill] = true;
            if self.ended.is_some() {
                slot.live_target = target;
                continue;
            }
            if self.clock == slot.born {
                slot.live.initialize(target);
            } else {
                slot.live.apply(
                    &RoomCommand {
                        changed: 2 | 16,
                        duration: slot.lock_history.len() as u32,
                        state: target,
                        ..RoomCommand::default()
                    },
                    self.clock,
                )?;
                slot.live.apply(
                    &RoomCommand {
                        changed: 8 | 32 | 256,
                        cleared: if target.valid & 256 == 0 { 256 } else { 0 },
                        state: target,
                        ..RoomCommand::default()
                    },
                    self.clock,
                )?;
            }
            slot.live_target = target;
        }
        Ok(())
    }
    pub fn new(prepared: Arc<PreparedSet>, metres: f64, scene: bool, spread: bool) -> Result<Self> {
        if !geometry::valid_scale(metres) {
            return Err(Error::InvalidArgument("Invalid room distance scale"));
        }
        let current = Box::new(Instance::new(prepared.clone(), 0)?);
        let paired = Arc::new(Mutex::new(BlockJob {
            current: current.group.clone(),
            incoming: None,
            current_output: current.output.clone(),
            incoming_output: None,
            start: 0,
            order: [0; MAX_SOURCES],
            sources: 0,
            draining: false,
            drain_remaining: 0,
            old_gain: [1.; BLOCK],
            new_gain: [0.; BLOCK],
            marks: [false; BLOCK],
            poses: [[0.; 3]; BLOCK],
            late_decoder: WorldTail::new_decoder(prepared.room.clone())?,
            late_output: [0.; BLOCK * 2],
            output: [0.; BLOCK * 2],
        }));
        drop(paired.lock().unwrap());
        Ok(Self {
            current,
            paired,
            incoming: None,
            pending: None,
            retired: None,
            phase: 0,
            warm_remaining: 0,
            fade_done: 0,
            drain_remaining: 0,
            incoming_request: 0,
            requested_revision: 0,
            applied_request: 0,
            transition_sample: 0,
            slots: Vec::new(),
            active: Vec::new(),
            order: Vec::new(),
            clock: 0,
            fill: 0,
            fifo: [0.; BLOCK * 2],
            marks: [false; BLOCK],
            geometry_marks: [false; BLOCK],
            poses: [[0.; 3]; BLOCK],
            pose: [0.; 3],
            pose_changed: true,
            metres,
            scene,
            spread,
            head_work: ResponseWork::new(&prepared.room)?,
            head_room: prepared.room.clone(),
            head_samples: [WeightedPosition::default(); MAX_SAMPLES],
            head_output: [0.; BLOCK * 2],
            ended: None,
            end_tail: 0,
            speaker_layouts: 0,
        })
    }
    /// Preparation call; source histories survive generation changes.
    pub fn configure(&mut self, descriptions: &[RoomDescription]) -> Result<()> {
        let block_start = self.clock - self.fill as u64;
        let history = self.info().tail_frames;
        let reusable: Vec<bool> = self
            .slots
            .iter()
            .map(|slot| {
                !slot.active
                    && slot
                        .retired_at
                        .is_some_and(|at| at.saturating_add(history) <= block_start)
            })
            .collect();
        if descriptions.len() > MAX_SOURCES
            || descriptions.iter().any(|d| {
                d.role > 2
                    || d.reserved != 0
                    || d.padding != 0
                    || d.position.iter().any(|v| !v.is_finite())
            })
        {
            return Err(Error::InvalidArgument("Invalid room source descriptions"));
        }
        for (i, d) in descriptions.iter().enumerate() {
            super::screen::Mapping::new(d.screens)?;
            if descriptions[..i].iter().any(|v| v.id == d.id)
                || self.slots.iter().enumerate().any(|(i, v)| {
                    v.description.same_source(d)
                        && (v.description.role != d.role || v.description.screens != d.screens)
                        && !reusable[i]
                })
            {
                return Err(Error::InvalidArgument(
                    "Duplicate room source or changed role/screen configuration",
                ));
            }
        }
        let missing = descriptions
            .iter()
            .filter(|d| !self.slots.iter().any(|v| v.description.same_source(d)))
            .count();
        let free = self
            .slots
            .iter()
            .enumerate()
            .filter(|(i, s)| {
                reusable[*i] && !descriptions.iter().any(|d| d.same_source(&s.description))
            })
            .count();
        let extra = missing.saturating_sub(free);
        if self.slots.len() + extra > MAX_SOURCES {
            return Err(Error::InvalidArgument(
                "Room source/history capacity exceeded",
            ));
        }
        self.current.reserve(self.slots.len() + extra)?;
        if let Some(incoming) = &mut self.incoming {
            incoming.reserve(self.slots.len() + extra)?;
        }
        if let Some((_, pending)) = &mut self.pending {
            pending.reserve(self.slots.len() + extra)?;
        }
        for slot in &mut self.slots {
            if !descriptions
                .iter()
                .any(|d| d.same_source(&slot.description))
            {
                slot.control.initialize(slot.control.at(self.clock));
                slot.live_target = slot.live.at(self.clock);
                slot.live.initialize(slot.live_target);
                if slot.active {
                    slot.retired_at = Some(self.clock);
                }
            }
            slot.active = false;
        }
        self.active.clear();
        for description in descriptions {
            let existing = self
                .slots
                .iter()
                .position(|v| v.description.same_source(description));
            let available = existing.or_else(|| {
                self.slots.iter().enumerate().position(|(i, s)| {
                    !s.active
                        && reusable.get(i).copied().unwrap_or(false)
                        && !descriptions.iter().any(|d| d.same_source(&s.description))
                })
            });
            let index = if let Some(index) = available {
                if reusable.get(index).copied().unwrap_or(false) {
                    self.slots[index] =
                        Slot::new(*description, &self.head_room, self.clock, self.metres == 0.)?;
                    self.current.reset_voice(index);
                    if let Some(v) = &mut self.incoming {
                        v.reset_voice(index);
                    }
                    if let Some((_, v)) = &mut self.pending {
                        v.reset_voice(index);
                    }
                }
                index
            } else {
                self.slots.push(Slot::new(
                    *description,
                    &self.head_room,
                    self.clock,
                    self.metres == 0.,
                )?);
                self.slots.len() - 1
            };
            self.slots[index].active = true;
            self.slots[index].retired_at = None;
            self.slots[index].description = *description;
            self.active.push(index);
        }
        // Retain the tail budget of previous topologies until reset: removed
        // speakers may still have a scheduled input or a decaying bass filter.
        if self.metres == 0. {
            for s in descriptions.iter().filter_map(|d| d.speaker) {
                self.speaker_layouts |= 1 << s.feed.layout as usize;
            }
        }
        self.order = (0..self.slots.len()).collect();
        self.order.sort_unstable_by_key(|i| {
            (
                self.slots[*i].description.id,
                self.slots[*i].description.generation,
            )
        });
        self.marks[self.fill] = true;
        self.geometry_marks[self.fill] = true;
        for slot in &mut self.slots {
            slot.hard[self.fill] = true;
        }
        self.current.prepared.workers.warm()?;
        if self.phase != 0 {
            self.current.query_caches(Some(&self.slots));
            if let Some(next) = &mut self.incoming {
                next.query_caches(Some(&self.slots));
            }
        }
        Ok(())
    }
    pub fn reset(&mut self, sample: u64) -> Result<()> {
        if !sample.is_multiple_of(2048) {
            return Err(Error::InvalidArgument(
                "Room preroll must start on a 2048-frame partition boundary",
            ));
        }
        // Reset is a preparation/control operation. A committed incoming room
        // becomes the sole configuration; an inaudible warmup is cancelled.
        if self.phase >= 2
            && let Some(incoming) = self.incoming.take()
        {
            self.current = incoming;
            self.applied_request = self.incoming_request;
        }
        self.incoming = None;
        self.pending = None;
        self.retired = None;
        self.phase = 0;
        self.sync_voice_pair();
        self.current.reset();
        self.speaker_layouts = 0;
        if self.metres == 0. {
            for s in self
                .active
                .iter()
                .filter_map(|i| self.slots[*i].description.speaker)
            {
                self.speaker_layouts |= 1 << s.feed.layout as usize;
            }
        }
        self.current.query_caches(None);
        for slot in &mut self.slots {
            slot.reset();
            slot.born = sample;
        }
        self.clock = sample;
        self.fill = 0;
        self.fifo.fill(0.);
        {
            let mut job = self.paired.lock().unwrap();
            job.late_decoder.reset();
            job.late_output.fill(0.);
            job.output.fill(0.);
        }
        self.marks.fill(false);
        self.geometry_marks.fill(false);
        self.pose_changed = true;
        self.ended = None;
        self.end_tail = 0;
        Ok(())
    }
    pub fn clear_generation(&mut self) {
        self.speaker_layouts = 0;
        self.slots.clear();
        self.active.clear();
        self.order.clear();
    }
    pub fn prime(&mut self, command: &RoomCommand, sample: u64) -> Result<()> {
        self.validate_command(command)?;
        if self.fill != 0 || sample > self.clock {
            return Err(Error::InvalidArgument(
                "Invalid room preroll control anchor",
            ));
        }
        let slot = &mut self.slots[self.active[command.element as usize]];
        if sample > 0 {
            slot.track_direction(slot.spatial_state(slot.control.at(sample - 1)));
        }
        slot.control.apply(command, sample)?;
        slot.track_direction(slot.spatial_state(slot.control.at(sample)));
        Ok(())
    }
    pub fn set_pose(&mut self, pose: [f32; 3]) -> Result<()> {
        if pose.iter().any(|v| !v.is_finite()) {
            return Err(Error::InvalidArgument("Invalid room head pose"));
        }
        if self.pose != pose {
            self.pose = pose;
            self.pose_changed = true;
        }
        Ok(())
    }
    pub fn end_input(&mut self) {
        if self.ended.is_none() {
            if self.phase < 2 {
                self.incoming = None;
                self.phase = 0;
            }
            self.end_tail = self.tail_frames();
            self.pending = None;
            self.sync_voice_pair();
            self.ended = Some(self.clock);
            for slot in &mut self.slots {
                slot.control.initialize(slot.control.at(self.clock));
                slot.live.initialize(slot.live.at(self.clock));
            }
            self.marks[self.fill] = true;
            self.geometry_marks[self.fill] = true;
        }
    }
    fn tail_frames(&self) -> usize {
        // Head-locked sources retain the initial dry propagation filters across
        // room switches, even when the new world's acoustic support is shorter.
        let head = self.head_room.short_taps - 1
            + self.head_room.experimental_delay()
            + super::diffuse_tail(self.head_room.profile.sample_rate)
            + BLOCK;
        self.incoming
            .as_ref()
            .map_or(
                self.current.prepared.tail_for_layouts(self.speaker_layouts),
                |v| {
                    self.current
                        .prepared
                        .tail_for_layouts(self.speaker_layouts)
                        .max(v.prepared.tail_for_layouts(self.speaker_layouts))
                },
            )
            .max(head)
    }
    fn pending_request(&self) -> u64 {
        self.pending
            .as_ref()
            .filter(|v| v.0 == self.requested_revision)
            .map_or(0, |v| v.0)
    }
    pub fn info(&self) -> RoomInfo {
        RoomInfo {
            input_frames: self.ended.unwrap_or(self.clock),
            latency_frames: (BLOCK + self.head_room.experimental_delay()) as u64,
            tail_frames: if self.ended.is_some() {
                self.end_tail as u64
            } else {
                self.tail_frames() as u64
            },
            source_count: self.active.len() as u32,
            material_guard_frames: self.current.prepared.room.profile.band_offset as u64,
            source_capacity: self.current.capacity() as u32,
            constrained_sources: self
                .slots
                .iter()
                .filter(|s| s.active)
                .filter_map(|s| self.position_for_slot(s))
                .filter(|p| p.constrained)
                .count() as u32,
            phase: if self.phase == 0 && self.pending_request() != 0 {
                1
            } else {
                self.phase
            },
            applied_request: self.applied_request,
            transition_sample: self.transition_sample,
            pending_request: if self.pending_request() != 0 {
                self.pending_request()
            } else if self.phase != 0 {
                self.incoming_request
            } else {
                0
            },
        }
    }
    pub fn source_position(&self, id: u64) -> Option<Position> {
        let slot = self
            .slots
            .iter()
            .find(|s| s.description.id == id && s.active)?;
        self.position_for_slot(slot)
    }
    fn position_for_slot(&self, slot: &Slot) -> Option<Position> {
        let room = if self.phase >= 2 {
            self.incoming.as_ref().unwrap_or(&self.current)
        } else {
            &self.current
        };
        let mut state = slot.control.at(self.ended.unwrap_or(self.clock));
        state = slot.spatial_state(state);
        let live = slot.live.at(self.ended.unwrap_or(self.clock));
        if live.valid & 256 != 0 {
            state.head_locked = live.head_locked;
        }
        if slot.description.role == 2 {
            let profile = &room.prepared.room.profile;
            let sub = slot
                .description
                .speaker
                .and_then(|s| s.feed.dual_lfe())
                .and_then(|side| {
                    profile
                        .calibration
                        .as_ref()?
                        .spatial_lfe
                        .as_ref()
                        .map(|pair| pair[side].position)
                });
            return geometry::position(
                profile,
                sub.filter(|_| self.metres == 0.).unwrap_or([
                    0.,
                    profile.reference_distance as f32,
                    0.,
                ]),
                1.,
                [1., 0., 0.],
            )
            .ok();
        }
        let profile = if state.head_locked != 0 {
            &self.head_room.profile
        } else {
            &room.prepared.room.profile
        };
        let mut fallback = slot.description.position;
        if state.head_locked == 0
            && let Some(speaker) = slot.speaker_for_state(&state)
            && profile
                .calibration
                .as_ref()
                .and_then(|c| c.trim(speaker.feed))
                .is_some()
        {
            state.position = speaker.position(state.position);
            fallback = speaker.position(fallback);
        }
        let shape = Shape::from_state(state, fallback, slot.description.role, self.spread);
        let shape = if self.metres == 0. {
            shape.map_room(
                profile,
                slot.last_direction,
                &slot.screen,
                state.valid & 128 != 0 && state.screen_reference != 0,
                slot.last_screen,
            )
        } else {
            shape
        };
        shape
            .primary(profile, self.metres, slot.last_direction)
            .ok()
    }
    /// The caller prepares `next` off the render worker. A displaced, inaudible
    /// candidate is returned to the caller for background destruction.
    pub fn validate_room(&self, next: &Instance, request: u64) -> Result<()> {
        if next.prepared.room.profile.sample_rate != self.head_room.profile.sample_rate {
            return Err(Error::InvalidArgument("活动房间会话不能改变采样率"));
        }
        if next.prepared.room.quality != self.head_room.quality {
            return Err(Error::InvalidArgument(
                "Room quality is fixed for the session",
            ));
        }
        if request < self.requested_revision {
            return Err(Error::InvalidArgument("Room switch has been superseded"));
        }
        if self.ended.is_some() || request == 0 || next.capacity() < self.slots.len() {
            return Err(Error::InvalidArgument(
                "Room switch is ended, invalid or under-prepared",
            ));
        }
        if next.prepared.room.profile.late_directions.len()
            != self.head_room.profile.late_directions.len()
            || next
                .prepared
                .room
                .profile
                .late_directions
                .iter()
                .zip(&self.head_room.profile.late_directions)
                .any(|(a, b)| a.map(f64::to_bits) != b.map(f64::to_bits))
        {
            return Err(Error::Unsupported(
                "Room switching requires the same world late-field direction basis",
            ));
        }
        if next.prepared.room.hrir.data.identity != self.head_room.hrir.data.identity
            || next.prepared.room.profile.alignment_guard
                != self.current.prepared.room.profile.alignment_guard
            || next.prepared.room.profile.band_offset
                != self.current.prepared.room.profile.band_offset
        {
            return Err(Error::Unsupported(
                "Room switching requires the same HRIR binding and alignment guard",
            ));
        }
        Ok(())
    }
    /// Notify the worker before asynchronous preparation completes (or fails).
    /// Superseded pending resources are reclaimed through `take_retired`, never
    /// destroyed here or started by render_block. An ongoing transition finishes.
    pub fn note_room_request(&mut self, request: u64) -> Result<()> {
        if request == 0 {
            return Err(Error::InvalidArgument("Invalid room request revision"));
        }
        self.requested_revision = self.requested_revision.max(request);
        Ok(())
    }
    pub fn queue_room(
        &mut self,
        next: Box<Instance>,
        request: u64,
    ) -> Result<[Option<Box<Instance>>; 2]> {
        self.validate_room(&next, request)?;
        self.note_room_request(request)?;
        if self.phase == 0
            && next
                .prepared
                .room
                .same_acoustics(&self.current.prepared.room)
        {
            self.applied_request = request;
            return Ok([Some(next), self.pending.take().map(|v| v.1)]);
        }
        if self
            .incoming
            .as_ref()
            .is_some_and(|v| v.prepared.room.same_acoustics(&next.prepared.room))
        {
            self.incoming_request = request;
            return Ok([Some(next), self.pending.take().map(|v| v.1)]);
        }
        if self.phase <= 1 && self.retired.is_none() {
            let old = self.incoming.replace(next);
            self.incoming_request = request;
            self.begin_warmup();
            Ok([old, None])
        } else {
            Ok([self.pending.replace((request, next)).map(|v| v.1), None])
        }
    }
    pub fn take_retired(&mut self) -> Option<Box<Instance>> {
        self.retired.take().or_else(|| {
            if self
                .pending
                .as_ref()
                .is_some_and(|v| v.0 < self.requested_revision)
            {
                self.pending.take().map(|v| v.1)
            } else {
                None
            }
        })
    }
    fn sync_voice_pair(&mut self) {
        let mut paired = self.paired.lock().unwrap();
        paired.current = self.current.group.clone();
        paired.incoming = self.incoming.as_ref().map(|v| v.group.clone());
        paired.current_output = self.current.output.clone();
        paired.incoming_output = self.incoming.as_ref().map(|v| v.output.clone());
    }
    fn begin_warmup(&mut self) {
        self.sync_voice_pair();
        self.current.query_caches(Some(&self.slots));
        if let Some(next) = &mut self.incoming {
            next.query_caches(Some(&self.slots));
        }
        let incoming = self.incoming.as_ref().expect("prepared room switch");
        // The first reflection target may be initialized between grid points.
        // Extend the total warmup as well as the filter-preparation window so
        // even short rooms discard that target before the crossfade starts.
        self.warm_remaining = (incoming.prepared.electrical_tail(self.speaker_layouts)
            + incoming.prepared.room.eq.taps
            + incoming.prepared.room.short_taps
            - 2
            + incoming
                .prepared
                .room
                .quality
                .reflection_history_frames_at(self.head_room.profile.sample_rate))
        .div_ceil(BLOCK)
            * BLOCK;
        self.fade_done = 0;
        self.phase = 1;
    }
    fn finish_switch(&mut self) {
        if let Some(next) = self.incoming.take() {
            self.retired = Some(std::mem::replace(&mut self.current, next));
            self.applied_request = self.incoming_request;
            self.current.query_caches(None);
        }
        self.sync_voice_pair();
        self.phase = 0;
    }
    fn validate_command(&self, c: &RoomCommand) -> Result<()> {
        if c.element as usize >= self.active.len()
            || c.reserved != 0
            || (c.changed | c.cleared) & !control::FIELDS != 0
        {
            return Err(Error::InvalidArgument("Invalid room source command"));
        }
        control::validate_state(&c.state)
    }
    pub fn process<'a, I>(
        &mut self,
        frames: usize,
        planes: I,
        initial: &[RoomCommand],
        events: &[RoomCommand],
        output: &mut [f32],
    ) -> Result<RoomInfo>
    where
        I: Iterator<Item = Option<&'a [f32]>> + Clone + ExactSizeIterator,
    {
        let _profile = super::profile::Guard::new(super::profile::Stage::SessionProcess);
        if frames > 65536
            || output.len() < frames * 2
            || planes.len() != self.active.len()
            || self
                .clock
                .checked_add(frames as u64 + u64::from(u32::MAX))
                .is_none()
        {
            return Err(Error::InvalidArgument("Invalid room frame dimensions"));
        }
        for plane in planes.clone().flatten() {
            if plane.len() < frames || plane[..frames].iter().any(|v| !v.is_finite()) {
                return Err(Error::InvalidArgument("Invalid room source PCM"));
            }
            if self.ended.is_some() && plane[..frames].iter().any(|v| *v != 0.) {
                return Err(Error::InvalidArgument("Room input has already ended"));
            }
        }
        if self.ended.is_some() && (!initial.is_empty() || !events.is_empty()) {
            return Err(Error::InvalidArgument(
                "Source controls are frozen while draining",
            ));
        }
        for command in initial {
            self.validate_command(command)?;
            if command.offset != 0 {
                return Err(Error::InvalidArgument("Room initial offset must be zero"));
            }
        }
        let mut previous = 0;
        for command in events {
            self.validate_command(command)?;
            if command.offset as usize >= frames || command.offset < previous {
                return Err(Error::InvalidArgument("Unordered room event offsets"));
            }
            previous = command.offset;
        }
        for command in initial {
            let slot = &mut self.slots[self.active[command.element as usize]];
            slot.control.initialize(command.state);
            slot.marks[self.fill] = true;
            slot.hard[self.fill] = true;
        }
        #[cfg(feature = "room-gpu-experiment")]
        if self.can_pipeline_gpu(initial, events) {
            self.process_gpu_pipeline(frames, planes, events, output)?;
            return Ok(self.info());
        }
        let mut event = 0;
        let mut frame = 0;
        while frame < frames {
            while event < events.len() && events[event].offset as usize == frame {
                let command = &events[event];
                let slot = &mut self.slots[self.active[command.element as usize]];
                slot.control.apply(command, self.clock)?;
                if (command.changed | command.cleared) & control::GEOMETRY_FIELDS != 0 {
                    slot.marks[self.fill] = true;
                    // Jumps, clears and reference-frame changes cannot wait for
                    // the reflection grid, even while another field is ramping.
                    slot.hard[self.fill] |= command.duration == 0
                        || command.cleared & control::GEOMETRY_FIELDS != 0
                        || command.changed & (64 | 128 | 256) != 0;
                }
                event += 1;
            }
            if self.fill == 0 {
                self.geometry_marks[self.fill] = true;
            }
            if self.fill == 0 || self.pose_changed {
                self.marks[self.fill] = true;
                self.pose_changed = false;
            }
            // No control event or DSP block boundary lies inside this span.
            // Finish each source's contiguous input while its control/delay
            // state is hot, preserving that source's exact sample order.
            let next_event = events.get(event).map_or(frames, |c| c.offset as usize);
            let count = (BLOCK - self.fill)
                .min(frames - frame)
                .min(next_event - frame);
            // The pose only changes between calls. Each source samples it at
            // its own update points, not only at the session's.
            self.poses[self.fill..self.fill + count].fill(self.pose);
            for slot in &mut self.slots {
                if !slot.active {
                    slot.input_span(
                        None,
                        self.clock,
                        self.fill,
                        self.scene,
                        &self.marks[self.fill..self.fill + count],
                    )?;
                }
            }
            for (index, plane) in self.active.iter().zip(planes.clone()) {
                self.slots[*index].input_span(
                    plane.map(|v| &v[frame..frame + count]),
                    self.clock,
                    self.fill,
                    self.scene,
                    &self.marks[self.fill..self.fill + count],
                )?;
            }
            output[frame * 2..(frame + count) * 2]
                .copy_from_slice(&self.fifo[self.fill * 2..(self.fill + count) * 2]);
            self.fill += count;
            self.clock += count as u64;
            frame += count;
            if self.fill == BLOCK {
                self.render_block()?;
                self.fill = 0;
                self.marks.fill(false);
                self.geometry_marks.fill(false);
                for slot in &mut self.slots {
                    slot.marks.fill(false);
                    slot.hard.fill(false);
                }
            }
        }
        if self
            .ended
            .is_some_and(|end| self.clock >= end + self.end_tail as u64)
            && self.phase >= 2
        {
            self.finish_switch();
        }
        Ok(self.info())
    }
    #[cfg(feature = "room-gpu-experiment")]
    fn can_pipeline_gpu(&self, initial: &[RoomCommand], events: &[RoomCommand]) -> bool {
        self.current.prepared.gpu_factory.is_some()
            && self.ended.is_none()
            && self.phase == 0
            && self.incoming.is_none()
            && self.pending.is_none()
            && initial
                .iter()
                .chain(events)
                .all(|c| (c.changed | c.cleared) & 256 == 0)
            && self.slots.iter().all(|slot| {
                slot.lock_sum == 0
                    && slot.head_signal.until <= self.clock - self.fill as u64
                    && slot.head.iter().all(|v| *v == 0.)
                    && slot.control.at(self.clock).head_locked == 0
                    && slot.live.at(self.clock).head_locked == 0
            })
    }
    #[cfg(feature = "room-gpu-experiment")]
    fn clear_gpu_input(&mut self) {
        self.fill = 0;
        self.marks.fill(false);
        self.geometry_marks.fill(false);
        for slot in &mut self.slots {
            slot.marks.fill(false);
            slot.hard.fill(false);
        }
    }
    #[cfg(feature = "room-gpu-experiment")]
    fn ingest_gpu_block<'a, I>(
        &mut self,
        frames: usize,
        planes: I,
        events: &[RoomCommand],
        mut frame: usize,
        mut event: usize,
    ) -> Result<(usize, usize)>
    where
        I: Iterator<Item = Option<&'a [f32]>> + Clone + ExactSizeIterator,
    {
        while frame < frames && self.fill < BLOCK {
            while event < events.len() && events[event].offset as usize == frame {
                let command = &events[event];
                let slot = &mut self.slots[self.active[command.element as usize]];
                slot.control.apply(command, self.clock)?;
                if (command.changed | command.cleared) & control::GEOMETRY_FIELDS != 0 {
                    slot.marks[self.fill] = true;
                    // Jumps, clears and reference-frame changes cannot wait for
                    // the reflection grid, even while another field is ramping.
                    slot.hard[self.fill] |= command.duration == 0
                        || command.cleared & control::GEOMETRY_FIELDS != 0
                        || command.changed & (64 | 128 | 256) != 0;
                }
                event += 1;
            }
            if self.fill == 0 {
                self.geometry_marks[self.fill] = true;
            }
            if self.fill == 0 || self.pose_changed {
                self.marks[self.fill] = true;
                self.pose_changed = false;
            }
            // No control event or DSP block boundary lies inside this span.
            // Finish each source's contiguous input while its control/delay
            // state is hot, preserving that source's exact sample order.
            let next_event = events.get(event).map_or(frames, |c| c.offset as usize);
            let count = (BLOCK - self.fill)
                .min(frames - frame)
                .min(next_event - frame);
            // The pose only changes between calls. Each source samples it at
            // its own update points, not only at the session's.
            self.poses[self.fill..self.fill + count].fill(self.pose);
            for slot in &mut self.slots {
                if !slot.active {
                    slot.input_span_gpu(
                        None,
                        self.clock,
                        self.fill,
                        self.scene,
                        &self.marks[self.fill..self.fill + count],
                        self.current.prepared.compact_control,
                    )?;
                }
            }
            for (index, plane) in self.active.iter().zip(planes.clone()) {
                self.slots[*index].input_span_gpu(
                    plane.map(|v| &v[frame..frame + count]),
                    self.clock,
                    self.fill,
                    self.scene,
                    &self.marks[self.fill..self.fill + count],
                    self.current.prepared.compact_control,
                )?;
            }
            self.fill += count;
            self.clock += count as u64;
            frame += count;
        }
        Ok((frame, event))
    }
    #[cfg(feature = "room-gpu-experiment")]
    fn process_gpu_pipeline<'a, I>(
        &mut self,
        frames: usize,
        planes: I,
        events: &[RoomCommand],
        output: &mut [f32],
    ) -> Result<()>
    where
        I: Iterator<Item = Option<&'a [f32]>> + Clone + ExactSizeIterator,
    {
        let (mut frame, mut event) = (0, 0);
        while frame < frames || self.fill == BLOCK {
            if self.fill < BLOCK {
                let begin = frame;
                let offset = self.fill;
                (frame, event) =
                    self.ingest_gpu_block(frames, planes.clone(), events, frame, event)?;
                output[begin * 2..frame * 2].copy_from_slice(&self.fifo[offset * 2..self.fill * 2]);
                if self.fill < BLOCK {
                    break;
                }
            }
            // Stable room, no head-locked signal or tail. The worker owns copies
            // of all input/metadata before the caller fills the following block.
            let start = self.clock - BLOCK as u64;
            self.current.prepare_render(
                &self.slots,
                &self.order,
                &self.marks,
                &self.poses,
                &[1.; BLOCK],
                start,
                self.metres,
                self.scene,
                self.spread,
                true,
                true,
            )?;
            {
                let mut job = self.paired.lock().unwrap();
                job.order[..self.order.len()].copy_from_slice(&self.order);
                job.sources = self.order.len();
                job.draining = false;
                job.drain_remaining = 0;
                job.old_gain.fill(1.);
                job.new_gain.fill(0.);
                job.marks = self.marks;
                job.poses = self.poses;
            }
            let workers = self.current.prepared.workers.clone();
            let job = self.paired.clone();
            let begin = frame;
            workers.run_overlapping(job, || {
                self.clear_gpu_input();
                if frame < frames {
                    (frame, event) =
                        self.ingest_gpu_block(frames, planes.clone(), events, frame, event)?;
                }
                Ok(())
            })?;
            self.fifo = self.paired.lock().unwrap().output;
            if self.fifo.iter().any(|v| !v.is_finite()) {
                return Err(Error::RenderFailed("Room DSP produced nonfinite PCM"));
            }
            // Finish the original FIFO reads. No worker work survives process(),
            // even when its output is only consumed by the next call.
            output[begin * 2..frame * 2].copy_from_slice(&self.fifo[..self.fill * 2]);
        }
        Ok(())
    }
    fn render_block(&mut self) -> Result<()> {
        let _profile = super::profile::Guard::new(super::profile::Stage::CanonicalBlock);
        let start = self.clock - BLOCK as u64;
        if self.phase == 0
            && self.retired.is_none()
            && self.pending_request() != 0
            && let Some((request, next)) = self.pending.take()
        {
            self.incoming = Some(next);
            self.incoming_request = request;
            self.begin_warmup();
        }
        let mut old_gain = [1.; BLOCK];
        let mut new_gain = [0.; BLOCK];
        if self.phase == 2 {
            for i in 0..BLOCK {
                let alpha = ((self.fade_done + i) as f32
                    / super::room_fade(self.head_room.profile.sample_rate) as f32)
                    .min(1.);
                old_gain[i] = 1. - alpha;
                new_gain[i] = alpha;
            }
        } else if self.phase == 3 {
            old_gain.fill(0.);
            new_gain.fill(1.);
        }
        self.current.prepare_render(
            &self.slots,
            &self.order,
            &self.marks,
            &self.poses,
            &old_gain,
            start,
            self.metres,
            self.scene,
            self.spread,
            self.phase != 3,
            true,
        )?;
        if let Some(incoming) = &mut self.incoming {
            incoming.prepare_render(
                &self.slots,
                &self.order,
                &self.marks,
                &self.poses,
                &new_gain,
                start,
                self.metres,
                self.scene,
                self.spread,
                true,
                // Incoming output is inaudible during warmup. EQ and all raw
                // convolution histories still advance. Targets only need one
                // complete transition window before their first audible sample.
                self.phase != 1
                    || self.warm_remaining
                        <= super::filter_fade(self.head_room.profile.sample_rate)
                            + 2 * BLOCK
                            + self
                                .head_room
                                .quality
                                .reflection_history_frames_at(self.head_room.profile.sample_rate),
            )?;
        }
        {
            let mut job = self.paired.lock().unwrap();
            job.start = start;
            job.order[..self.order.len()].copy_from_slice(&self.order);
            job.sources = self.order.len();
            job.draining = self.phase == 3;
            job.drain_remaining = self.drain_remaining;
            job.old_gain = old_gain;
            job.new_gain = new_gain;
            job.marks = self.marks;
            job.poses = self.poses;
        }
        // A single owned job covers voices, fixed-order reduction, the world
        // field and its decoder: one pool handoff per block for any source
        // count. Nested stages stay on the same worker pool.
        self.current.prepared.workers.run(self.paired.clone())?;
        self.fifo = self.paired.lock().unwrap().output;
        for index in &self.order {
            let slot = &mut self.slots[*index];
            if slot.description.role == 2 {
                continue;
            }
            if slot.head.iter().any(|v| *v != 0.) {
                if start >= slot.head_signal.until {
                    slot.head_signal.reset();
                }
                slot.head_signal.until = self.clock + slot.head_signal.filter.len() as u64 / 2 - 1;
            }
            if start >= slot.head_signal.until {
                continue;
            }
            slot.head_signal.convolution.begin(&slot.head)?;
            let mut begin = 0;
            while begin < BLOCK {
                // Pose changes are not update points for head-locked dry paths.
                let end = (begin + 1..BLOCK)
                    .find(|i| self.geometry_marks[*i] || slot.marks[*i])
                    .unwrap_or(BLOCK);
                if start + begin as u64 >= slot.born {
                    let shape = Shape::from_state(
                        slot.states[begin],
                        slot.description.position,
                        slot.description.role,
                        self.spread,
                    );
                    let shape = if self.metres == 0. {
                        let state = slot.states[begin];
                        shape.map_room(
                            &self.head_room.profile,
                            slot.directions[begin],
                            &slot.screen,
                            state.valid & 128 != 0 && state.screen_reference != 0,
                            slot.previous_screens[begin],
                        )
                    } else {
                        shape
                    };
                    slot.head_signal.update(
                        &self.head_room,
                        shape,
                        slot.directions[begin],
                        self.metres,
                        self.scene,
                        &mut self.head_samples,
                        &mut self.head_work,
                    )?;
                    slot.head_signal.convolution.render_range(
                        begin,
                        end - begin,
                        &mut self.head_output,
                    )?;
                    for i in begin..end {
                        for ear in 0..2 {
                            self.fifo[2 * i + ear] += self.head_output[ear * BLOCK + i];
                        }
                    }
                }
                begin = end;
            }
        }
        if self.fifo.iter().any(|v| !v.is_finite()) {
            return Err(Error::RenderFailed("Room DSP produced nonfinite PCM"));
        }
        match self.phase {
            1 => {
                self.warm_remaining = self.warm_remaining.saturating_sub(BLOCK);
                if self.warm_remaining == 0 {
                    self.phase = 2;
                    self.transition_sample = self.clock;
                }
            }
            2 => {
                self.fade_done += BLOCK;
                if self.fade_done >= super::room_fade(self.head_room.profile.sample_rate) {
                    self.phase = 3;
                    self.drain_remaining =
                        self.current.prepared.tail_for_layouts(self.speaker_layouts) - BLOCK;
                }
            }
            3 => {
                self.drain_remaining = self.drain_remaining.saturating_sub(BLOCK);
                if self.drain_remaining == 0 {
                    self.finish_switch();
                }
            }
            _ => {}
        }
        Ok(())
    }
}
