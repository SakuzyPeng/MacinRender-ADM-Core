//! Static speaker directions reported by ISpatialAudioClient::GetStaticObjectPosition
//! on Windows 11 x64 build 26200 (2026-12-09). Angles use ADM +left/+up and
//! are rounded to 0.001 degrees. These snapshots do not select an OS format.
use super::Layout;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum WindowsGeometry {
    SpatialOff,
    Sonic,
    DolbyAtmosHeadphones,
    DtsHeadphoneX,
}

impl WindowsGeometry {
    pub(super) const ALL: [Self; 4] = [
        Self::SpatialOff,
        Self::Sonic,
        Self::DolbyAtmosHeadphones,
        Self::DtsHeadphoneX,
    ];

    /// None means that this output role has no measured static counterpart.
    pub fn direction(self, layout: &str, label: &str) -> Option<[f32; 2]> {
        let [layer, side @ (b'+' | b'-'), bearing @ ..] = label.as_bytes() else {
            return None;
        };
        // Front, side, back, top front, top back (absolute azimuth), height.
        let [front, surround, back, top_front, top_back, height] = match self {
            Self::SpatialOff => [30., 100., 150., 30., 150., 60.],
            Self::Sonic => [30., 90., 135., 55.860, 124.140, 45.],
            Self::DolbyAtmosHeadphones => [26., 90., 142.5, 45., 135., 45.],
            Self::DtsHeadphoneX => [30., 90., 135., 45., 135., 45.],
        };
        let (az, el) = match (layer, bearing) {
            (b'M', b"000") => (0., 0.),
            (b'M', b"030") => (front, 0.),
            (b'M', b"090") => (surround, 0.),
            // Windows 5.x bed order binds the only surround pair to BackLeft/Right.
            (b'M', b"110") if matches!(layout, "0+5+0" | "2+5+0" | "4+5+0") => (back, 0.),
            (b'M', b"110") => (surround, 0.),
            (b'M', b"135" | b"150") => (back, 0.),
            (b'M', b"180") => (180., 0.),
            (b'U', b"030" | b"045" | b"070") => (top_front, height),
            (b'U', b"110") if layout == "4+5+0" => (top_back, height),
            (b'U', b"135" | b"150") => (top_back, height),
            (b'B', b"045") => (top_front, -height),
            (b'B', b"135") => (top_back, -height),
            _ => return None,
        };
        Some([if *side == b'-' { -az } else { az }, el])
    }

    pub(super) fn layouts(self) -> &'static [Layout] {
        use std::sync::OnceLock;
        static WINDOWS: [OnceLock<Vec<Layout>>; 4] = [const { OnceLock::new() }; 4];
        WINDOWS[self as usize].get_or_init(|| self.build(&super::tables().standard))
    }

    fn build(self, standard: &[Layout]) -> Vec<Layout> {
        standard
            .iter()
            .filter(|l| {
                matches!(
                    l.id,
                    "0+5+0"
                        | "2+5+0"
                        | "4+5+0"
                        | "wav71"
                        | "4+7+0"
                        | "4+5+4"
                        | "9.1.6"
                        | "9+10+3"
                        | "8.1.4.4"
                )
            })
            .cloned()
            .map(|mut l| {
                for s in &mut l.speakers {
                    if let Some([az, el]) = self.direction(l.id, s.label) {
                        s.azimuth = az;
                        s.elevation = el;
                        s.azimuth_range = Some([az; 2]);
                        s.elevation_range = Some([el; 2]);
                    }
                }
                l
            })
            .collect()
    }
}
