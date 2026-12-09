//! The Scene output session (`mradm-engine` `scene::output`) and its device: the session opens
//! the device (`device_island`), pulls it, and orders the device calls of play, pause, epochs,
//! volume and status as the C++ `SceneOutputSession` did. Errors use the render boundary.
use super::device_island::{
    Device, DeviceIslands, Devices, HARDWARE, NULL_BACKEND, SYSTEM_SPATIAL,
};
use super::engine_scene::EngineSceneStream;
use super::{Error, bad};
use crate::hptf::settings::Settings;
use mradm_engine::scene::output::Session;
use mradm_scene::layouts::{self, Geometry};
use std::ffi::c_void;
use std::marker::PhantomPinned;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::ptr;
use std::sync::{Mutex, MutexGuard};

/// A Scene output session handle; `session` drops before `device`.
///
/// The started device's callback holds this object's address, so it is `!Unpin` and handed out
/// only pinned: safe code cannot move it while the audio thread may still call back.
///
/// ```compile_fail,E0277
/// use mradm_ffi::api::scene_stream::EngineSceneOutput;
/// use std::pin::Pin;
///
/// fn unpin(output: Pin<Box<EngineSceneOutput>>) -> Box<EngineSceneOutput> {
///     Pin::into_inner(output)
/// }
/// ```
pub struct EngineSceneOutput {
    session: Session,
    device: Device,
    /// Serialises control calls and holds the device underrun count at the current epoch's start.
    control: Mutex<u64>,
    _pinned: PhantomPinned,
}

impl EngineSceneOutput {
    /// Opens the device of `kind` (`SceneOutputKind`: 0 system spatial over `layout` in `geometry`,
    /// 1 the stereo hardware device `device_id`, 2 the null backend) and the session over it
    /// (`mradm_engine_scene_output_open`).
    ///
    /// The output is returned pinned: the device callback keeps its address until the drop,
    /// which parks the session and then stops the device.
    ///
    /// # Safety
    ///
    /// `devices` is null or points at the device island table, valid for the process.
    pub unsafe fn open(
        stream: &EngineSceneStream,
        kind: u32,
        layout: &[u8],
        geometry: u32,
        device_id: &[u8],
        devices: *const DeviceIslands,
    ) -> Result<Pin<Box<Self>>, Error> {
        let devices = Devices::new(devices).ok_or_else(|| bad("无效设备表"))?;
        let layout = String::from_utf8_lossy(layout).into_owned();
        let (_, channels) = stream.stream.output_format();
        let device = if kind == KIND_SYSTEM_SPATIAL {
            let geometry = if geometry == 1 {
                Geometry::Apple
            } else {
                Geometry::Standard
            };
            if layouts::find(&layout, &geometry)
                .is_none_or(|l| l.speakers.len() != channels as usize)
            {
                return Err(invalid(
                    "Scene output layout does not match the rendered channels",
                ));
            }
            let geometry = u32::from(geometry == Geometry::Apple);
            devices.open(SYSTEM_SPATIAL, &layout, geometry, b"")?
        } else {
            if kind == KIND_STEREO && channels != 2 {
                return Err(invalid("Stereo output requires two rendered channels"));
            }
            let device_kind = if kind == KIND_NULL {
                NULL_BACKEND
            } else {
                HARDWARE
            };
            devices.open(device_kind, "", 0, device_id)?
        };
        start(stream, device, kind != KIND_SYSTEM_SPATIAL)
    }

    pub fn pause(&self) {
        let _control = self.lock();
        self.park();
    }

    pub fn play(&self) {
        let _control = self.lock();
        self.session.play();
        self.device.resume();
    }

    /// A stale epoch is rejected before the device queue is disturbed; otherwise park, flush the
    /// device and reset to `target`.
    pub fn begin_epoch(&self, epoch: u64, target: i64) -> Result<(), Error> {
        let mut underruns_at_epoch_start = self.lock();
        self.session.check_epoch(epoch)?;
        self.park();
        self.device.flush();
        self.session.reset_epoch(epoch, target)?;
        *underruns_at_epoch_start = self.device.progress().underruns;
        Ok(())
    }

    pub fn set_volume(&self, gain: f32) -> Result<(), Error> {
        let _control = self.lock();
        self.session.set_volume(gain)?;
        self.device.set_volume(gain);
        Ok(())
    }

    /// Designs prepared settings for the stream's rate and publishes them.
    pub fn set_hptf_settings(&self, settings: &Settings) -> Result<(), Error> {
        let s = &self.session;
        s.check_hptf_settings()?;
        let snapshot = settings
            .design(s.sample_rate())
            .map_err(|(code, message)| Error {
                code,
                message: message.into_bytes(),
                context: Vec::new(),
            })?;
        s.publish_hptf(snapshot)
    }

    pub fn hptf_snapshot(&self) -> mradm_dsp::hptf::StereoSnapshot {
        self.session.hptf_snapshot()
    }

    pub fn status(&self) -> EngineSceneOutputStatus {
        let underruns_at_epoch_start = self.lock();
        let mut progress = self.device.progress();
        if !progress.media_clock {
            progress.underruns = progress.underruns.saturating_sub(*underruns_at_epoch_start);
        }
        let v = self.session.status(progress);
        EngineSceneOutputStatus {
            state: v.state as u32,
            epoch: v.epoch,
            consumed_frames: v.consumed_frames,
            presented_frames: v.presented_frames,
            queued_frames: v.queued_frames,
            underruns: v.underruns,
            media_clock: u32::from(v.media_clock),
            recovering: u32::from(v.recovering),
            failed: u32::from(v.failed),
            ended: u32::from(v.ended),
        }
    }

    fn lock(&self) -> MutexGuard<'_, u64> {
        self.control.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn park(&self) {
        self.session.park();
        self.device.pause();
    }
}

impl Drop for EngineSceneOutput {
    fn drop(&mut self) {
        self.session.park();
        self.device.stop();
    }
}

/// `SceneOutputKind`.
const KIND_SYSTEM_SPATIAL: u32 = 0;
const KIND_STEREO: u32 = 1;
const KIND_NULL: u32 = 2;

/// `AudioDeviceProgress`.
#[repr(C)]
pub struct EngineSceneDeviceProgress {
    pub presented_frames: u64,
    pub media_clock: u32,
    pub failed: u32,
    pub recovering: u32,
    pub using_fallback: u32,
    pub underruns: u64,
}

/// `SceneDeviceStatus`; `state` is `SceneOutputState`.
#[repr(C)]
pub struct EngineSceneOutputStatus {
    pub state: u32,
    pub epoch: u64,
    pub consumed_frames: u64,
    pub presented_frames: u64,
    pub queued_frames: u64,
    pub underruns: u64,
    pub media_clock: u32,
    pub recovering: u32,
    pub failed: u32,
    pub ended: u32,
}

/// The device callback: pull the session, mark the device's end at EOS and release, as the
/// former C++ callback did. Never waits or allocates.
unsafe extern "C" fn pull(
    user: *mut c_void,
    output: *mut f32,
    output_len: usize,
    frames: usize,
    begins_callback: u32,
) -> usize {
    let h = unsafe { &*user.cast::<EngineSceneOutput>() };
    let s = &h.session;
    if output_len != 0 && (output.is_null() || output_len > isize::MAX as usize / 4) {
        return 0;
    }
    let output: &mut [f32] = if output_len == 0 {
        &mut []
    } else {
        unsafe { std::slice::from_raw_parts_mut(output, output_len) }
    };
    // The pull counts itself before anything can fail, so a caught panic still releases.
    let result = catch_unwind(AssertUnwindSafe(|| {
        s.pull_in_callback(output, frames, begins_callback != 0)
    }));
    let (frames, eos, active) = match result {
        Ok(p) => (p.frames, p.eos, p.active),
        Err(_) => (0, false, true),
    };
    if active {
        if eos {
            h.device.mark_end();
        }
        s.release();
    }
    frames
}

/// The session over `device`, started and paused (`SceneOutputSession::create_with_device`).
fn start(
    stream: &EngineSceneStream,
    device: Device,
    protect_stereo: bool,
) -> Result<Pin<Box<EngineSceneOutput>>, Error> {
    let session = Session::new(stream.stream.clone(), protect_stereo, device.has_volume())?;
    let (channels, rate) = (session.channels(), session.sample_rate());
    let output = Box::pin(EngineSceneOutput {
        session,
        device,
        control: Mutex::new(0),
        _pinned: PhantomPinned,
    });
    // The address is taken only after pinning; it stays valid until the output drops.
    let user = ptr::from_ref::<EngineSceneOutput>(&output)
        .cast_mut()
        .cast();
    // A failed start drops the output: park, then stop, as the C++ destructor did.
    output.device.start(channels, rate, user, pull)?;
    output.device.pause();
    Ok(output)
}

fn invalid(message: &str) -> Error {
    Error {
        code: 1,
        message: message.as_bytes().to_vec(),
        context: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::device_island::DeviceTable;
    use super::*;
    use mradm_dsp::hptf as dsp;
    use mradm_dsp::room::screen::RoomScreenGeometry;
    use mradm_engine::backend::{BinauralSpreadMode, RoomRequest, Screens, SpeakerSpread};
    use mradm_engine::request::Selection;
    use mradm_engine::scene::{renderer, stream::Config};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    static ENTERED: AtomicBool = AtomicBool::new(false);
    static RELEASE: AtomicBool = AtomicBool::new(false);

    /// A device whose progress query blocks until released, holding the output's control lock.
    unsafe extern "C" fn blocking(_: *mut c_void, _: *mut EngineSceneDeviceProgress) {
        ENTERED.store(true, Ordering::SeqCst);
        while !RELEASE.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn within(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + limit;
        while !done() {
            if Instant::now() > end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    fn test_stream() -> Box<EngineSceneStream> {
        let renderer = renderer::Config {
            selection: Selection::SafBinaural,
            layout_id: b"binaural",
            geometry: Default::default(),
            speaker_spread: SpeakerSpread::Automatic,
            binaural_spread: BinauralSpreadMode::Automatic,
            split_power: false,
            smoothing_frames: 0,
            sample_rate: 48000,
            sofa: None,
            screens: Screens {
                has_reference: false,
                reference: RoomScreenGeometry::default(),
                has_reproduction: false,
                reproduction: RoomScreenGeometry::default(),
            },
            room: RoomRequest {
                package: None,
                hrir: b"",
                metres: 0.,
                quality: 0,
            },
            sink: true,
        };
        let config = Config {
            output_sample_rate: 48000,
            output_ring_frames: 1 << 16,
            ..Config::default()
        };
        super::super::engine_scene::create_stream(&config, &renderer).unwrap()
    }

    #[test]
    fn a_new_epoch_counts_only_device_underruns_after_the_reset() {
        use std::sync::atomic::AtomicU64;
        unsafe extern "C" fn progress(ctx: *mut c_void, out: *mut EngineSceneDeviceProgress) {
            unsafe { (*out).underruns = (&*ctx.cast::<AtomicU64>()).load(Ordering::Relaxed) };
        }
        let underruns = AtomicU64::new(2);
        let table = DeviceTable {
            ctx: std::ptr::from_ref(&underruns).cast_mut().cast(),
            progress: Some(progress),
            ..DeviceTable::empty()
        };
        let stream = test_stream();
        let output = start(&stream, unsafe { Device::adopt(&table) }, true).unwrap();
        assert_eq!(output.status().underruns, 2);
        output.begin_epoch(1, 0).unwrap();
        assert_eq!(output.status().underruns, 0);
        underruns.store(3, Ordering::Relaxed);
        assert_eq!(output.status().underruns, 1);
        assert!(output.begin_epoch(1, 0).is_err());
        assert_eq!(output.status().underruns, 1);
    }

    /// An HpTF publication designs and publishes while a status query holds the control lock
    /// (formerly the C++ `hptf_parameters_test` over the SDK `SceneOutputSession`, R3 D2); the
    /// epoch reset then adopts the complete shared or independent target.
    #[test]
    fn hptf_publication_does_not_wait_for_a_status_query() {
        let band = dsp::Band {
            kind: dsp::BandKind::Peaking,
            enabled: true,
            frequency: 1000.,
            gain_db: 3.,
            q: 1.,
        };
        let profile = |preamp_db| dsp::Profile {
            preamp_db,
            bands: vec![band],
        };
        for independent in [false, true] {
            ENTERED.store(false, Ordering::SeqCst);
            RELEASE.store(false, Ordering::SeqCst);
            let stream = test_stream();
            let table = DeviceTable::progress_only(blocking);
            let output = start(&stream, unsafe { Device::adopt(&table) }, true).unwrap();
            let settings = if independent {
                Settings::for_test(
                    [
                        profile(-3.),
                        dsp::Profile {
                            preamp_db: -9.,
                            bands: Vec::new(),
                        },
                    ],
                    82,
                    true,
                )
            } else {
                Settings::for_test([profile(-6.), profile(-6.)], 81, false)
            };
            let output = &*output;
            std::thread::scope(|scope| {
                let status = scope.spawn(|| output.status());
                let in_progress = within(Duration::from_secs(5), || ENTERED.load(Ordering::SeqCst));
                let setter = scope.spawn(|| output.set_hptf_settings(&settings));
                let published = within(Duration::from_secs(5), || setter.is_finished());
                RELEASE.store(true, Ordering::SeqCst);
                status.join().unwrap();
                setter.join().unwrap().unwrap();
                assert!(in_progress, "the status query holds the control lock");
                assert!(
                    published,
                    "the publication does not wait for output control"
                );
            });
            output.begin_epoch(1, 0).unwrap();
            let snapshot = output.hptf_snapshot();
            let [left, right] = &snapshot.coefficients;
            let expected = if independent {
                (82, -3., -9.)
            } else {
                (81, -6., -6.)
            };
            assert_eq!(
                (snapshot.revision, left.preamp_db, right.preamp_db),
                expected
            );
        }
    }
}
