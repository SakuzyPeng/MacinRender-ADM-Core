//! Per-emitter short paths and one shared world-space late field. Input gain and
//! ADM semantic expansion belong to the session adapter, not the room model.
use super::{
    BLOCK,
    geometry::{Position, Rotation, WeightedPosition},
    partition::{Dynamic, InputHistory, Long, LongReader, SharedLongHistory},
    prepared::{PreparedRoom, ResponseWork},
};
use crate::{Error, Result};
use rayon::prelude::*;
use std::sync::{Arc, Mutex};

pub struct Emitter {
    #[cfg(feature = "room-gpu-experiment")]
    pub(crate) gpu: Option<super::gpu_experiment::Voice>,
    room: Arc<PreparedRoom>,
    direct_eq: Long,
    wet_eq: Long,
    eq_shared: bool,
    direct_history: InputHistory,
    wet_history: InputHistory,
    direct: Dynamic,
    early: Dynamic,
    send: Dynamic,
    send_impulse: Vec<f32>,
    direct_input: [f32; BLOCK],
    wet_input: [f32; BLOCK],
    scaled: [f32; BLOCK],
    pub position: Position,
    initialized: bool,
    early_initialized: bool,
    /// Reflections and late send lag a direct-only update (ADR 0020).
    early_stale: bool,
    render_direct: bool,
    orientation: [f32; 3],
    early_orientation: [f32; 3],
    early_rotation: Rotation,
    pose_budget_cosine: f64,
}

impl Emitter {
    pub fn new(room: Arc<PreparedRoom>, position: Position) -> Result<Self> {
        let pose_budget_cosine = libm::cos(room.quality.reflection_pose_degrees().to_radians());
        let early_taps = room.short_taps;
        Ok(Self {
            #[cfg(feature = "room-gpu-experiment")]
            gpu: None,
            direct_eq: Long::new(room.eq.clone())?,
            wet_eq: Long::new(room.eq.clone())?,
            eq_shared: true,
            direct_history: InputHistory::with_policy(
                room.short_taps.max(room.send_taps),
                room.quality.fft(),
            )?,
            wet_history: InputHistory::with_policy(
                room.short_taps.max(room.send_taps),
                room.quality.fft(),
            )?,
            direct: Dynamic::reader_at_rate(
                2,
                room.short_taps,
                room.quality.fft(),
                room.profile.sample_rate,
            )?,
            early: Dynamic::reader_at_rate(
                room.early_channels(),
                early_taps,
                room.quality.fft(),
                room.profile.sample_rate,
            )?,
            send: Dynamic::reader_at_rate(
                room.field_inputs,
                room.send_taps,
                room.quality.fft(),
                room.profile.sample_rate,
            )?,
            send_impulse: vec![0.; room.send_taps * room.field_inputs],
            direct_input: [0.; BLOCK],
            wet_input: [0.; BLOCK],
            scaled: [0.; BLOCK],
            room,
            position,
            initialized: false,
            early_initialized: false,
            early_stale: false,
            render_direct: true,
            orientation: [0.; 3],
            early_orientation: [0.; 3],
            early_rotation: Rotation::new([0.; 3])?,
            pose_budget_cosine,
        })
    }

    #[cfg(feature = "room-gpu-experiment")]
    pub(crate) fn enable_gpu(&mut self) -> Result<()> {
        self.gpu = Some(super::gpu_experiment::Voice::new(self.room.clone())?);
        // These readers retain only the original clocks and the FFT scratch used
        // by shared input history. Actual short-path targets reside in the backend.
        self.direct =
            Dynamic::reader_at_rate(2, 1, self.room.quality.fft(), self.room.profile.sample_rate)?;
        self.early =
            Dynamic::reader_at_rate(2, 1, self.room.quality.fft(), self.room.profile.sample_rate)?;
        Ok(())
    }
    #[cfg(feature = "room-gpu-experiment")]
    pub(crate) fn stagger_eq(&mut self, phase: usize) -> Result<()> {
        self.direct_eq.initialize_phase(phase)?;
        self.wet_eq.initialize_phase(phase)
    }
    fn prepare_short(
        &mut self,
        sources: &[WeightedPosition],
        rotation: &Rotation,
        direct: bool,
        early: bool,
        work: &mut ResponseWork,
    ) -> Result<()> {
        #[cfg(feature = "room-gpu-experiment")]
        if let Some(gpu) = &mut self.gpu {
            if direct {
                gpu.target(0, self.direct.gpu_clock().0, sources, *rotation)?;
            }
            if early {
                gpu.target(1, self.early.gpu_clock().0, sources, *rotation)?;
            }
            return Ok(());
        }
        work.build_branches(&self.room, sources, rotation, direct, early)?;
        let taps = self.room.short_taps;
        if direct {
            self.direct
                .set_target_support(&work.impulse[..2 * taps], work.direct_support)?;
        }
        if early {
            self.early
                .set_target_support(&work.impulse[2 * taps..], work.early_support)?;
        }
        Ok(())
    }

    pub fn reset(&mut self) {
        self.reset_at(0);
    }

    pub(crate) fn reset_for_source(&mut self, id: u64, start: u64) {
        #[cfg(feature = "room-gpu-experiment")]
        if self.gpu.is_some() {
            // GPU EQ uses the slot phase configured during preparation.
            self.reset();
            return;
        }
        let offset = if self.room.quality.is_deferred() {
            (start % 2048) as usize + super::quality::Quality::stagger_phase(id)
        } else {
            0
        };
        self.reset_at(offset);
    }

    fn reset_at(&mut self, offset: usize) {
        #[cfg(feature = "room-gpu-experiment")]
        if let Some(gpu) = &mut self.gpu {
            gpu.reset();
        }
        self.direct_eq.reset_at(offset);
        self.wet_eq.reset_at(offset);
        self.direct_history.reset();
        self.wet_history.reset();
        self.direct.reset();
        self.early.reset();
        self.send.reset();
        self.eq_shared = true;
        self.initialized = false;
        self.early_initialized = false;
        self.early_stale = false;
        self.render_direct = true;
    }

    pub fn update(
        &mut self,
        position: Position,
        orientation: [f32; 3],
        work: &mut ResponseWork,
    ) -> Result<()> {
        self.update_sources(
            position,
            &[WeightedPosition {
                position,
                weight: 1.,
            }],
            orientation,
            false,
            true,
            false,
            work,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn update_sources(
        &mut self,
        position: Position,
        sources: &[WeightedPosition],
        orientation: [f32; 3],
        force: bool,
        early: bool,
        defer_early: bool,
        work: &mut ResponseWork,
    ) -> Result<()> {
        // ADR 0020: an update that only moves the source may refresh
        // the direct path alone. Reflections and the late send follow at the
        // next full update; a pose change always updates every branch.
        if defer_early
            && early
            && self.initialized
            && self.early_initialized
            && orientation == self.orientation
        {
            if !force && position.point == self.position.point {
                return Ok(());
            }
            self.prepare_short(
                sources,
                &Rotation::new(orientation)?,
                self.render_direct,
                false,
                work,
            )?;
            self.position = position;
            self.early_stale = true;
            return Ok(());
        }
        let early_stale = early && self.early_stale;
        if self.initialized
            && !force
            && position.point == self.position.point
            && orientation == self.orientation
            && (!early || self.early_initialized)
            && !early_stale
        {
            return Ok(());
        }
        // Only the deferred branches are out of date.
        let direct = self.render_direct
            && !(early_stale
                && !force
                && position.point == self.position.point
                && orientation == self.orientation);
        let moved =
            force || !self.initialized || position.point != self.position.point || early_stale;
        let rotation = Rotation::new(orientation)?;
        self.prepare_short(sources, &rotation, direct, early, work)?;
        if early {
            self.early_stale = false;
        }
        if early {
            self.early_initialized = true;
            self.early_orientation = orientation;
            self.early_rotation = rotation;
        }
        if moved {
            self.room.late_send_many(sources, &mut self.send_impulse)?;
            self.send.set_target(&self.send_impulse)?;
        }
        self.position = position;
        self.orientation = orientation;
        self.initialized = true;
        Ok(())
    }

    /// Keep direct sound current while bounding the pose held by reflections.
    /// The caller supplies an absolute sample-grid deadline and hard-event bypass.
    #[allow(clippy::too_many_arguments)]
    pub fn update_sources_with_pose_budget(
        &mut self,
        position: Position,
        sources: &[WeightedPosition],
        orientation: [f32; 3],
        force: bool,
        early: bool,
        defer_geometry: bool,
        defer_pose: bool,
        work: &mut ResponseWork,
    ) -> Result<()> {
        if self.room.quality.reflection_pose_degrees() == 0. {
            return self.update_sources(
                position,
                sources,
                orientation,
                force,
                early,
                defer_geometry,
                work,
            );
        }
        let geometry_changed = force || position.point != self.position.point;
        let geometry_pending = geometry_changed || self.early_stale;
        let direct_changed = geometry_changed || orientation != self.orientation;
        let pose_pending = orientation != self.early_orientation;
        if self.initialized
            && !direct_changed
            && !geometry_pending
            && (!early || (self.early_initialized && !pose_pending))
        {
            return Ok(());
        }
        let rotation = Rotation::new(orientation)?;
        // Preserve the v1 geometry catch-up caused by a new head pose in Realtime.
        // Light decouples head-tracking updates from staggered source reflections.
        let catch_up_geometry = self.room.quality == super::quality::Quality::Realtime
            && orientation != self.orientation
            && geometry_pending;
        let hold_pose = !catch_up_geometry
            && (!pose_pending
                || (defer_pose
                    && rotation.difference_cosine(&self.early_rotation)
                        >= self.pose_budget_cosine));
        if early
            && self.initialized
            && self.early_initialized
            && (defer_geometry || !geometry_pending)
            && hold_pose
        {
            if !direct_changed {
                return Ok(());
            }
            if self.render_direct {
                self.prepare_short(sources, &rotation, true, false, work)?;
            }
            self.early_stale |= geometry_changed;
            self.position = position;
            self.orientation = orientation;
            return Ok(());
        }
        let direct = self.render_direct && (!self.initialized || direct_changed);
        self.prepare_short(sources, &rotation, direct, early, work)?;
        if early {
            self.early_initialized = true;
            self.early_stale = false;
            self.early_orientation = orientation;
            self.early_rotation = rotation;
        }
        if !self.initialized || geometry_pending {
            self.room.late_send_many(sources, &mut self.send_impulse)?;
            self.send.set_target(&self.send_impulse)?;
        }
        self.position = position;
        self.orientation = orientation;
        self.initialized = true;
        Ok(())
    }

    /// Overwrite direct / early stereo planes and mono late send. The wet send
    /// scales excitation before EQ, so a room switch retains the old EQ tail.
    pub fn process(
        &mut self,
        input: &[f32],
        wet_gain: &[f32],
        direct: &mut [f32],
        early: &mut [f32],
        send: &mut [f32],
    ) -> Result<()> {
        if !self.initialized {
            return Err(Error::InvalidArgument("Unprepared room emitter"));
        }
        self.begin(input, wet_gain)?;
        self.render_range(0, BLOCK, direct, early, send)
    }
    pub fn begin(&mut self, input: &[f32], wet_gain: &[f32]) -> Result<()> {
        self.begin_branches(input, wet_gain, true)
    }
    /// Once an outgoing room has completed its direct fade, that branch cannot
    /// become audible again. Wet EQ and all reflected/send history still run.
    pub fn begin_branches(&mut self, input: &[f32], wet_gain: &[f32], direct: bool) -> Result<()> {
        let _profile = super::profile::Guard::new(super::profile::Stage::EmitterBegin);
        if input.len() != BLOCK || wet_gain.len() != BLOCK {
            return Err(Error::InvalidArgument(
                "Unprepared room emitter or invalid block",
            ));
        }
        let unity = wet_gain.iter().all(|v| *v == 1.);
        if self.eq_shared && (!unity || !direct) {
            self.wet_eq.copy_history_from(&self.direct_eq)?;
            self.wet_history.copy_history_from(&self.direct_history)?;
            self.eq_shared = false;
        }
        self.render_direct = direct;
        if let Some(gain) = self.room.eq_scalar {
            if direct {
                if gain == 1. {
                    self.direct
                        .begin_with_history(&mut self.direct_history, input)?;
                } else {
                    for (dst, &src) in self.direct_input.iter_mut().zip(input) {
                        *dst = src * gain;
                    }
                    self.direct
                        .begin_with_history(&mut self.direct_history, &self.direct_input)?;
                }
            }
            if !self.eq_shared {
                for ((dst, &src), &wet) in self.wet_input.iter_mut().zip(input).zip(wet_gain) {
                    *dst = (src * wet) * gain;
                }
                self.early
                    .begin_with_history(&mut self.wet_history, &self.wet_input)?;
            } else {
                self.early.begin_shared();
            }
        } else {
            if direct {
                self.direct_eq.process(input, &mut self.direct_input)?;
                self.direct
                    .begin_with_history(&mut self.direct_history, &self.direct_input)?;
            }
            if !self.eq_shared {
                for i in 0..BLOCK {
                    self.scaled[i] = input[i] * wet_gain[i];
                }
                self.wet_eq.process(&self.scaled, &mut self.wet_input)?;
                self.early
                    .begin_with_history(&mut self.wet_history, &self.wet_input)?;
            } else {
                self.early.begin_shared();
            }
        }
        self.send.begin_shared();
        #[cfg(feature = "room-gpu-experiment")]
        if let Some(gpu) = &mut self.gpu {
            gpu.inputs(
                &self.direct_history,
                if self.eq_shared {
                    &self.direct_history
                } else {
                    &self.wet_history
                },
            );
        }
        Ok(())
    }
    pub fn render_range(
        &mut self,
        offset: usize,
        frames: usize,
        direct: &mut [f32],
        early: &mut [f32],
        send: &mut [f32],
    ) -> Result<()> {
        let _profile = super::profile::Guard::new(super::profile::Stage::EmitterConvolution);
        #[cfg(feature = "room-gpu-experiment")]
        if let Some(gpu) = &mut self.gpu {
            if self.render_direct {
                gpu.render(0, self.direct.gpu_clock().1, offset, frames)?;
                self.direct.gpu_advance(offset, frames)?;
            }
            gpu.render(1, self.early.gpu_clock().1, offset, frames)?;
            self.early.gpu_advance(offset, frames)?;
            let history = if self.eq_shared {
                &self.direct_history
            } else {
                &self.wet_history
            };
            return self.send.render_shared_range(history, offset, frames, send);
        }
        if self.render_direct {
            self.direct
                .render_shared_range(&self.direct_history, offset, frames, direct)?;
        } else {
            for ear in 0..2 {
                direct[ear * BLOCK + offset..ear * BLOCK + offset + frames].fill(0.);
            }
        }
        let history = if self.eq_shared {
            &self.direct_history
        } else {
            &self.wet_history
        };
        self.early
            .render_shared_range(history, offset, frames, early)?;
        self.send.render_shared_range(history, offset, frames, send)
    }
}

struct Decoder {
    convolution: Option<Dynamic>,
    query: Option<super::hrir::TimeQuery>,
    face: usize,
    filter: Vec<f32>,
    field: Vec<LongReader>,
    input: [f32; BLOCK],
    output: [f32; BLOCK * 2],
}

impl Decoder {
    fn render_field(&mut self, histories: &[SharedLongHistory]) -> Result<()> {
        let mut pairs = self.field.iter_mut().zip(histories);
        let (first, history) = pairs
            .next()
            .ok_or(Error::InvalidArgument("Missing room field history"))?;
        first.render(history, &mut self.input)?;
        for (reader, history) in pairs {
            let mut extra = [0.; BLOCK];
            reader.render(history, &mut extra)?;
            for (output, sample) in self.input.iter_mut().zip(extra) {
                *output += sample;
            }
        }
        Ok(())
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum TailKind {
    Combined,
    Field,
    Decoder,
}
/// A decoder subrange with one head pose. Splitting only where the pose
/// changes is bit-identical to splitting at every control mark: an unchanged
/// pose never retargets, and subranges keep Dynamic's per-sample order.
#[derive(Clone, Copy)]
struct Segment {
    begin: usize,
    end: usize,
    changed: bool,
    rotation: Rotation,
}
struct Decoders {
    #[cfg(feature = "room-gpu-experiment")]
    gpu_late: Option<GpuLate>,
    room: Arc<PreparedRoom>,
    decoders: Vec<Decoder>,
    orientation: [f32; 3],
    held_rotation: Rotation,
    pose_budget_cosine: f64,
    initialized: bool,
    changed: bool,
    begin: bool,
    offset: usize,
    frames: usize,
    source: Vec<f32>,
    history: Vec<SharedLongHistory>,
    parallel: bool,
    kind: TailKind,
    segments: Vec<Segment>,
}
impl Decoders {
    fn render(&mut self) -> Result<()> {
        let _profile = super::profile::Guard::new(if self.kind == TailKind::Field {
            super::profile::Stage::LateField
        } else {
            super::profile::Stage::LateDecoder
        });
        if self.kind == TailKind::Field || (self.kind == TailKind::Combined && self.begin) {
            for (history, source) in self
                .history
                .iter_mut()
                .zip(self.source.as_chunks::<BLOCK>().0)
            {
                history.begin(source)?;
            }
        }
        if self.kind == TailKind::Field {
            let history = &self.history;
            let process = |decoder: &mut Decoder| decoder.render_field(history);
            if self.parallel && self.decoders.len() >= 8 {
                self.decoders.par_iter_mut().try_for_each(process)?;
            } else {
                self.decoders.iter_mut().try_for_each(process)?;
            }
            return Ok(());
        }
        let rotation = Rotation::new(self.orientation)?;
        let changed = self.changed;
        let begin = self.begin;
        let offset = self.offset;
        let frames = self.frames;
        let history = &self.history;
        let combined = self.kind == TailKind::Combined;
        let render = |(decoder, direction): (&mut Decoder, &[f64; 3])| -> Result<()> {
            if begin {
                if combined {
                    decoder.render_field(history)?;
                }
                decoder
                    .convolution
                    .as_mut()
                    .unwrap()
                    .begin(&decoder.input)?;
            }
            if changed {
                decoder.query.as_mut().unwrap().query(
                    rotation.apply(*direction),
                    &mut decoder.face,
                    &mut decoder.filter,
                )?;
                decoder
                    .convolution
                    .as_mut()
                    .unwrap()
                    .set_target(&decoder.filter)?;
            }
            decoder
                .convolution
                .as_mut()
                .unwrap()
                .render_range(offset, frames, &mut decoder.output)
        };
        if self.parallel && self.decoders.len() >= 8 {
            self.decoders
                .par_iter_mut()
                .zip(self.room.profile.late_directions.par_iter())
                .try_for_each(render)?;
        } else {
            self.decoders
                .iter_mut()
                .zip(&self.room.profile.late_directions)
                .try_for_each(render)?;
        }
        self.begin = false;
        self.changed = false;
        Ok(())
    }
}
impl super::workers::Work for Mutex<Decoders> {
    fn run(&self) -> Result<()> {
        self.lock().unwrap().render()
    }
}

/// One world direction for one canonical block: the current and incoming room
/// fields, the serial drain/switch merge, and every head-pose segment of its
/// decoder. The per-direction arithmetic matches the former three-stage path.
fn render_direction(
    decoder: &mut Decoder,
    direction: &[f64; 3],
    current: (&mut Decoder, &[SharedLongHistory], usize),
    mut incoming: Option<(&mut Decoder, &[SharedLongHistory])>,
    segments: &[Segment],
) -> Result<()> {
    let (current, current_history, current_frames) = current;
    {
        let _profile = super::profile::Guard::new(super::profile::Stage::LateField);
        current.render_field(current_history)?;
        if let Some((next, history)) = incoming.as_mut() {
            next.render_field(history)?;
        }
    }
    for (i, value) in decoder.input.iter_mut().enumerate() {
        // A draining room contributes an exact zero after its final sample.
        *value = if i >= current_frames {
            0.
        } else {
            current.input[i]
        };
        if let Some((next, _)) = &incoming {
            *value += next.input[i];
        }
    }
    let Decoder {
        convolution,
        query,
        face,
        filter,
        input,
        output,
        ..
    } = decoder;
    let convolution = convolution.as_mut().unwrap();
    convolution.begin(input)?;
    for segment in segments {
        if segment.changed {
            query
                .as_mut()
                .unwrap()
                .query(segment.rotation.apply(*direction), face, filter)?;
            convolution.set_target(filter)?;
        }
        convolution.render_range(segment.begin, segment.end - segment.begin, output)?;
    }
    Ok(())
}
pub struct WorldTail {
    group: Arc<Mutex<Decoders>>,
    workers: Arc<super::workers::Workers>,
}
#[cfg(feature = "room-gpu-experiment")]
struct GpuLate {
    backend: Box<dyn super::gpu_experiment::LateBackend>,
    ready: Vec<f32>,
    pending: bool,
    reset: bool,
}
impl WorldTail {
    #[cfg(feature = "room-gpu-experiment")]
    pub(crate) fn enable_gpu_late(
        &mut self,
        factory: &dyn super::gpu_experiment::Factory,
    ) -> Result<()> {
        let mut group = self.group.lock().unwrap();
        if group.kind != TailKind::Field || group.room.quality != super::quality::Quality::Realtime
        {
            return Err(Error::Unsupported(
                "GPU late field requires realtime field kind",
            ));
        }
        if group.room.field_buses() != 1 {
            return Ok(());
        }
        if let Some(backend) = factory.create_late(group.room.clone())? {
            group.gpu_late = Some(GpuLate {
                backend,
                ready: vec![0.; group.decoders.len() * 2048],
                pending: false,
                reset: true,
            });
            group.history[0].disable_stagger();
            for decoder in &mut group.decoders {
                decoder.field[0].enable_gpu_tail();
            }
        }
        Ok(())
    }
    pub fn new(room: Arc<PreparedRoom>) -> Result<Self> {
        Self::new_kind(room, TailKind::Combined)
    }
    pub fn new_field(room: Arc<PreparedRoom>) -> Result<Self> {
        Self::new_kind(room, TailKind::Field)
    }
    pub fn new_decoder(room: Arc<PreparedRoom>) -> Result<Self> {
        Self::new_kind(room, TailKind::Decoder)
    }
    fn new_kind(room: Arc<PreparedRoom>, kind: TailKind) -> Result<Self> {
        let count = room.field_channels();
        let inputs = room.field_buses();
        let stagger = room.quality.is_deferred() && count >= 8;
        let decoder_taps = room.decoder_hrir.output_taps;
        let point_decoder = kind != TailKind::Field && room.early_channels() == 2;
        let decoders = (0..count)
            .map(|index| {
                Ok(Decoder {
                    convolution: if point_decoder {
                        Some(Dynamic::with_rate(
                            2,
                            decoder_taps,
                            room.quality.fft(),
                            room.profile.sample_rate,
                        )?)
                    } else {
                        None
                    },
                    field: if kind != TailKind::Decoder {
                        let phase = if stagger { index % 8 } else { 0 };
                        (0..inputs)
                            .map(|i| {
                                LongReader::new_with_phase(
                                    room.late[i * count + index].clone(),
                                    phase,
                                )
                            })
                            .collect::<Result<_>>()?
                    } else {
                        Vec::new()
                    },
                    query: if point_decoder {
                        Some(super::hrir::TimeQuery::reference(
                            room.decoder_hrir.clone(),
                        )?)
                    } else {
                        None
                    },
                    face: usize::MAX,
                    filter: vec![0.; if point_decoder { decoder_taps * 2 } else { 0 }],
                    input: [0.; BLOCK],
                    output: [0.; BLOCK * 2],
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let pose_budget_cosine = libm::cos(room.quality.late_pose_degrees().to_radians());
        let held_rotation = Rotation::new([0.; 3])?;
        let mut result = Self {
            group: Arc::new(Mutex::new(Decoders {
                #[cfg(feature = "room-gpu-experiment")]
                gpu_late: None,
                history: if kind != TailKind::Decoder {
                    (0..inputs)
                        .map(|i| SharedLongHistory::new_staggered(&room.late[i * count], stagger))
                        .collect::<Result<_>>()?
                } else {
                    Vec::new()
                },
                room,
                decoders,
                orientation: [0.; 3],
                held_rotation,
                pose_budget_cosine,
                initialized: false,
                changed: false,
                begin: false,
                offset: 0,
                frames: 0,
                source: vec![0.; inputs * BLOCK],
                parallel: true,
                kind,
                segments: Vec::with_capacity(BLOCK),
            })),
            workers: super::workers::shared()?,
        };
        // macOS initializes std::Mutex lazily. Touch it in preparation.
        result.reset();
        Ok(result)
    }
    pub fn reset(&mut self) {
        let mut group = self.group.lock().unwrap();
        #[cfg(feature = "room-gpu-experiment")]
        if let Some(gpu) = &mut group.gpu_late {
            // Complete any in-flight old epoch before reusing its buffers, but
            // discard its result at the next begin_field rather than installing it.
            gpu.reset = true;
        }
        for decoder in &mut group.decoders {
            if let Some(convolution) = &mut decoder.convolution {
                convolution.reset();
            }
            for field in &mut decoder.field {
                field.reset();
            }
        }
        group.initialized = false;
        for history in &mut group.history {
            history.reset();
        }
        group.changed = false;
        group.begin = false;
    }
    pub fn set_parallel(&mut self, enabled: bool) {
        self.group.lock().unwrap().parallel = enabled;
    }
    pub fn update(&mut self, orientation: [f32; 3]) -> Result<()> {
        let mut group = self.group.lock().unwrap();
        if group.kind == TailKind::Field {
            return Err(Error::InvalidArgument(
                "World field does not accept head pose",
            ));
        }
        Rotation::new(orientation)?;
        if !group.initialized || group.orientation != orientation {
            group.changed = true;
            group.orientation = orientation;
            group.initialized = true;
        }
        Ok(())
    }
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) -> Result<()> {
        self.begin(input)?;
        self.render_range(0, BLOCK, output)
    }
    pub fn begin(&mut self, input: &[f32]) -> Result<()> {
        let mut group = self.group.lock().unwrap();
        if group.kind != TailKind::Combined || input.len() != group.source.len() {
            return Err(Error::InvalidArgument("Invalid combined late decoder"));
        }
        group.source.copy_from_slice(input);
        group.begin = true;
        Ok(())
    }
    pub fn process_field(&mut self, input: &[f32], output: &mut [f32]) -> Result<()> {
        let parallel;
        {
            let mut group = self.group.lock().unwrap();
            if group.kind != TailKind::Field
                || input.len() != group.source.len()
                || output.len() != group.decoders.len() * BLOCK
            {
                return Err(Error::InvalidArgument("Invalid room field buffers"));
            }
            group.source.copy_from_slice(input);
            parallel = group.parallel && group.decoders.len() >= 8;
        }
        if parallel {
            self.workers.run(self.group.clone())?;
        } else {
            self.group.lock().unwrap().render()?;
        }
        let group = self.group.lock().unwrap();
        for (out, decoder) in output
            .as_chunks_mut::<BLOCK>()
            .0
            .iter_mut()
            .zip(&group.decoders)
        {
            out.copy_from_slice(&decoder.input);
        }
        Ok(())
    }
    /// Field kind: advance the shared input history for this block. Its
    /// directional FIRs are rendered by the decoder's `render_world` pass.
    pub fn begin_field(&mut self, input: &[f32]) -> Result<()> {
        self.begin_field_at(0, input)
    }
    pub(crate) fn begin_field_at(&mut self, start: u64, input: &[f32]) -> Result<()> {
        let mut group = self.group.lock().unwrap();
        if group.kind != TailKind::Field || input.len() != group.source.len() {
            return Err(Error::InvalidArgument("Invalid room field buffers"));
        }
        #[cfg(feature = "room-gpu-experiment")]
        {
            let Decoders {
                gpu_late,
                decoders,
                history,
                ..
            } = &mut *group;
            if let Some(gpu) = gpu_late {
                if gpu.pending {
                    gpu.backend.finish(&mut gpu.ready)?;
                    gpu.pending = false;
                    if !gpu.reset {
                        for (decoder, ready) in
                            decoders.iter_mut().zip(gpu.ready.as_chunks::<2048>().0)
                        {
                            decoder.field[0].install_gpu_tail(ready)?;
                        }
                    }
                }
                let history = &mut history[0];
                history.begin(input)?;
                if let Some(row) = history.gpu_tail_row() {
                    gpu.backend.submit(row, gpu.reset)?;
                    gpu.reset = false;
                    gpu.pending = true;
                }
                return Ok(());
            }
        }
        for (history, plane) in group.history.iter_mut().zip(input.as_chunks::<BLOCK>().0) {
            history.begin_at(start, plane)?;
        }
        Ok(())
    }
    /// Decoder kind: one pass over world directions per canonical block. Each
    /// direction renders the current (and incoming) field after `begin_field`,
    /// keeps samples from `current_frames` onward at zero, and decodes each
    /// head-pose segment. Outputs are reduced afterwards in direction order.
    pub fn render_world(
        &mut self,
        current: &WorldTail,
        current_frames: usize,
        incoming: Option<&WorldTail>,
        marks: &[bool; BLOCK],
        poses: &[[f32; 3]; BLOCK],
        output: &mut [f32],
    ) -> Result<()> {
        self.render_world_at(0, current, current_frames, incoming, marks, poses, output)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_world_at(
        &mut self,
        start: u64,
        current: &WorldTail,
        current_frames: usize,
        incoming: Option<&WorldTail>,
        marks: &[bool; BLOCK],
        poses: &[[f32; 3]; BLOCK],
        output: &mut [f32],
    ) -> Result<()> {
        let _profile = super::profile::Guard::new(super::profile::Stage::LateDecoder);
        // Never fall back to Rayon's global pool from a non-room thread.
        let in_pool = self.workers.in_pool();
        let mut world = self.group.lock().unwrap();
        let mut current = current.group.lock().unwrap();
        let mut incoming = incoming.map(|v| v.group.lock().unwrap());
        let count = world.decoders.len();
        if world.kind != TailKind::Decoder
            || current.kind != TailKind::Field
            || current.decoders.len() != count
            || incoming
                .as_ref()
                .is_some_and(|v| v.kind != TailKind::Field || v.decoders.len() != count)
            || output.len() != BLOCK * 2
            || current_frames > BLOCK
        {
            return Err(Error::InvalidArgument("Invalid room world decoder pass"));
        }
        let Decoders {
            room,
            decoders,
            orientation,
            held_rotation,
            pose_budget_cosine,
            initialized,
            segments,
            ..
        } = &mut *world;
        let pose_limit = room.quality.late_pose_degrees();
        let pose_period = room
            .quality
            .reflection_pose_frames_at(room.profile.sample_rate) as u64;
        // Same pose updates as one `update` per control mark, with bounded hold in Light.
        segments.clear();
        for (i, pose) in poses.iter().enumerate() {
            let due = pose_period != 0 && (start + i as u64).is_multiple_of(pose_period);
            if i != 0 && !marks[i] && !due {
                continue;
            }
            let rotation = Rotation::new(*pose)?;
            let changed = if pose_limit == 0. {
                let changed = !*initialized || *orientation != *pose;
                if changed {
                    *orientation = *pose;
                    *held_rotation = rotation;
                    *initialized = true;
                }
                changed
            } else {
                let pending = !*initialized || *orientation != *pose;
                let hold = *initialized
                    && (!pending
                        || (!due
                            && rotation.difference_cosine(held_rotation) >= *pose_budget_cosine));
                if !hold {
                    *orientation = *pose;
                    *held_rotation = rotation;
                    *initialized = true;
                    true
                } else {
                    false
                }
            };
            if i == 0 || changed {
                if let Some(last) = segments.last_mut() {
                    last.end = i;
                }
                segments.push(Segment {
                    begin: i,
                    end: BLOCK,
                    changed,
                    rotation: *held_rotation,
                });
            }
        }
        let segments = segments.as_slice();
        let directions = &room.profile.late_directions;
        let Decoders {
            decoders: current_decoders,
            history: current_history,
            ..
        } = &mut *current;
        let current_history = current_history.as_slice();
        let parallel = in_pool && count >= 8;
        if let Some(next) = incoming.as_deref_mut() {
            let Decoders {
                decoders: next_decoders,
                history: next_history,
                ..
            } = next;
            let next_history = next_history.as_slice();
            let task = |(((decoder, direction), current), next): (
                ((&mut Decoder, &[f64; 3]), &mut Decoder),
                &mut Decoder,
            )| {
                render_direction(
                    decoder,
                    direction,
                    (current, current_history, current_frames),
                    Some((next, next_history)),
                    segments,
                )
            };
            if parallel {
                decoders
                    .par_iter_mut()
                    .zip(directions.par_iter())
                    .zip(current_decoders.par_iter_mut())
                    .zip(next_decoders.par_iter_mut())
                    .try_for_each(task)?;
            } else {
                decoders
                    .iter_mut()
                    .zip(directions)
                    .zip(current_decoders.iter_mut())
                    .zip(next_decoders.iter_mut())
                    .try_for_each(task)?;
            }
        } else {
            let task =
                |((decoder, direction), current): ((&mut Decoder, &[f64; 3]), &mut Decoder)| {
                    render_direction(
                        decoder,
                        direction,
                        (current, current_history, current_frames),
                        None,
                        segments,
                    )
                };
            if parallel {
                decoders
                    .par_iter_mut()
                    .zip(directions.par_iter())
                    .zip(current_decoders.par_iter_mut())
                    .try_for_each(task)?;
            } else {
                decoders
                    .iter_mut()
                    .zip(directions)
                    .zip(current_decoders.iter_mut())
                    .try_for_each(task)?;
            }
        }
        // Direction order is independent of worker scheduling.
        output.fill(0.);
        for decoder in decoders.iter() {
            for (destination, value) in output.iter_mut().zip(&decoder.output) {
                *destination += *value;
            }
        }
        world.begin = false;
        world.changed = false;
        Ok(())
    }
    pub fn begin_world(&mut self, input: &[f32]) -> Result<()> {
        let mut group = self.group.lock().unwrap();
        if group.kind != TailKind::Decoder || input.len() != group.decoders.len() * BLOCK {
            return Err(Error::InvalidArgument("Invalid room world decoder input"));
        }
        for (decoder, input) in group
            .decoders
            .iter_mut()
            .zip(input.as_chunks::<BLOCK>().0.iter())
        {
            decoder.input.copy_from_slice(input);
        }
        group.begin = true;
        Ok(())
    }
    pub fn render_range(&mut self, offset: usize, frames: usize, output: &mut [f32]) -> Result<()> {
        let count;
        {
            let mut group = self.group.lock().unwrap();
            if output.len() != BLOCK * 2
                || group.kind == TailKind::Field
                || !group.initialized
                || offset > BLOCK
                || frames > BLOCK - offset
            {
                return Err(Error::InvalidArgument("Unprepared room late decoder"));
            }
            group.offset = offset;
            group.frames = frames;
            count = if group.parallel {
                group.decoders.len()
            } else {
                0
            };
        }
        if count >= 8 {
            self.workers.run(self.group.clone())?;
        } else {
            self.group.lock().unwrap().render()?;
        }
        let group = self.group.lock().unwrap();
        for ear in 0..2 {
            output[ear * BLOCK + offset..ear * BLOCK + offset + frames].fill(0.);
        }
        // Direction order is independent of worker scheduling.
        for decoder in &group.decoders {
            for ear in 0..2 {
                let begin = ear * BLOCK + offset;
                for (destination, value) in output[begin..begin + frames]
                    .iter_mut()
                    .zip(&decoder.output[begin..begin + frames])
                {
                    *destination += *value;
                }
            }
        }
        Ok(())
    }
}

/// Preparation / verification helper. Returns interleaved stereo and never
/// includes reference-layout distance calibration. Audio callers use sessions.
pub fn impulse(
    room: Arc<PreparedRoom>,
    position: Position,
    orientation: [f32; 3],
) -> Result<Vec<f32>> {
    let mut work = ResponseWork::new(&room)?;
    let mut emitter = Emitter::new(room.clone(), position)?;
    let mut field = WorldTail::new(room.clone())?;
    // A background room preparation must never occupy the playback pool while
    // synthesizing its common LFE kernel. Arithmetic and reduction order agree.
    field.set_parallel(false);
    emitter.update(position, orientation, &mut work)?;
    field.update(orientation)?;
    let frames = room.history_frames() + 1;
    let mut result = vec![0.; frames * 2];
    let mut input = [0.; BLOCK];
    let wet_gain = [1.; BLOCK];
    let mut direct = [0.; BLOCK * 2];
    let mut early = [0.; BLOCK * 2];
    let mut send = vec![0.; BLOCK * room.field_inputs];
    let mut field_input = vec![0.; BLOCK * room.field_buses()];
    let mut late = [0.; BLOCK * 2];
    input[0] = 1.;
    for start in (0..frames).step_by(BLOCK) {
        emitter.process(&input, &wet_gain, &mut direct, &mut early, &mut send)?;
        field_input[..send.len()].copy_from_slice(&send);
        if field_input.len() > send.len() && room.scatter_send_gain(Default::default()) != 0. {
            field_input[send.len()..].copy_from_slice(&send);
        }
        field.process(&field_input, &mut late)?;
        for i in 0..BLOCK.min(frames - start) {
            result[(start + i) * 2] = (direct[i] + early[i]) + late[i];
            result[(start + i) * 2 + 1] = (direct[BLOCK + i] + early[BLOCK + i]) + late[BLOCK + i];
        }
        input.fill(0.);
    }
    Ok(result)
}
