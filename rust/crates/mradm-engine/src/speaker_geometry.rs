//! Measured output directions for an existing loudspeaker layout. All changes are private
//! to the request. Input ADM metadata, output labels, LFE and channel order stay unchanged.
use crate::request::{Error, Selection, canonical_layout, code};
use mradm_json::{Map, Value};
use mradm_scene::layouts::{self, Geometry, Layout};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

const SCHEMA: &str = "mradm.speaker-geometry.v1";
const MAX_BYTES: usize = 1024 * 1024;

fn invalid(message: impl Into<String>) -> Error {
    Error::new(code::INVALID_ARGUMENT, message, "speaker geometry")
}

fn standard(id: &str) -> Result<&'static Layout, Error> {
    canonical_layout(id.as_bytes())
        .filter(|id| *id != "0+2+0")
        .and_then(|id| layouts::find(id, &Geometry::Standard))
        .ok_or_else(|| invalid(format!("Unknown multichannel loudspeaker layout '{id}'")))
}

fn fields<'a>(v: &'a Value, keys: &[&str]) -> Result<&'a Map, Error> {
    let map = v
        .as_object()
        .ok_or_else(|| invalid("Expected a speaker geometry JSON object"))?;
    if let Some(key) = map.keys().find(|k| !keys.contains(&k.as_str())) {
        return Err(invalid(format!("Unknown speaker geometry field '{key}'")));
    }
    Ok(map)
}

pub fn parse(json: &[u8]) -> Result<Geometry, Error> {
    if json.len() > MAX_BYTES {
        return Err(invalid("Speaker geometry exceeds 1 MiB"));
    }
    if json.contains(&0) {
        return Err(invalid("Unexpected NUL in speaker geometry JSON"));
    }
    let doc = mradm_json::parse(json)
        .map_err(|e| invalid(format!("Invalid speaker geometry JSON: {e}")))?;
    let profile = fields(&doc, &["schema", "output_layout", "speakers"])?;
    if profile.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return Err(invalid(format!(
            "Expected speaker geometry schema '{SCHEMA}'"
        )));
    }
    let id = profile
        .get("output_layout")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("Missing speaker geometry output_layout"))?;
    let mut layout = standard(id)?.clone();
    let rows = profile
        .get("speakers")
        .and_then(Value::as_array)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| invalid("Speaker geometry needs a non-empty speakers array"))?;
    let mut seen = vec![false; layout.speakers.len()];
    for row in rows {
        let row = fields(row, &["label", "azimuth", "elevation"])?;
        let label = row
            .get("label")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("Missing speaker label"))?;
        let Some((i, s)) = layout
            .speakers
            .iter_mut()
            .enumerate()
            .find(|(_, s)| s.label == label)
        else {
            return Err(invalid(format!("Unknown speaker '{label}' in {id}")));
        };
        if s.is_lfe || seen[i] {
            return Err(invalid(format!(
                "LFE or repeated speaker '{label}' in {id}"
            )));
        }
        seen[i] = true;
        let angle = |key, limit| {
            row.get(key)
                .and_then(Value::as_f64)
                .filter(|v| v.abs() <= limit)
                .map(|v| v as f32)
                .ok_or_else(|| {
                    invalid(format!(
                        "Speaker '{label}' needs a finite {key} in [-{limit}, {limit}] degrees"
                    ))
                })
        };
        s.azimuth = angle("azimuth", 180.)?;
        s.elevation = angle("elevation", 90.)?;
        s.azimuth_range = Some([s.azimuth; 2]);
        s.elevation_range = Some([s.elevation; 2]);
    }
    // At the poles azimuth is immaterial, and +180 and -180 are the same meridian.
    for (i, s) in layout
        .speakers
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.is_lfe)
    {
        if let Some(other) = layout.speakers[..i].iter().find(|o| {
            !o.is_lfe
                && o.elevation == s.elevation
                && (s.elevation.abs() == 90.
                    || o.azimuth == s.azimuth
                    || (s.azimuth.abs() == 180. && o.azimuth.abs() == 180.))
        }) {
            return Err(invalid(format!(
                "Speakers '{}' and '{}' have the same direction",
                other.label, s.label
            )));
        }
    }
    Ok(Geometry::Custom(Arc::new(layout)))
}

pub fn load(path: &Path) -> Result<Geometry, Error> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| {
            Error::new(
                code::IO_ERROR,
                format!("Cannot read speaker geometry: {e}"),
                path.display().to_string(),
            )
        })?;
    parse(&bytes)
}

/// Checks the effective renderer and layout, after resolving "auto" and layout aliases.
pub(crate) fn validate(
    geometry: &Geometry,
    renderer: Selection,
    layout: &[u8],
) -> Result<(), Error> {
    if matches!(geometry, Geometry::Custom(_) | Geometry::Windows(_))
        && !matches!(
            renderer,
            Selection::Ear | Selection::Saf | Selection::TripleBalance
        )
    {
        let source = if matches!(geometry, Geometry::Custom(_)) {
            "Custom speaker geometry".to_owned()
        } else {
            format!("Speaker geometry '{}'", geometry.name())
        };
        return Err(Error::new(
            code::UNSUPPORTED,
            format!("{source} requires EAR, SAF VBAP or Triple Balance loudspeaker output"),
            "",
        ));
    }
    if let Geometry::Custom(profile) = geometry
        && profile.id.as_bytes() != layout
        && canonical_layout(layout) != Some(profile.id)
    {
        return Err(invalid(format!(
            "Speaker geometry for '{}' cannot be used with output layout '{}'",
            profile.id,
            String::from_utf8_lossy(layout)
        )));
    }
    Ok(())
}

/// An editable complete profile in output-channel order, excluding the LFE channels.
pub fn template(id: &str) -> Result<String, Error> {
    template_for(id, &Geometry::Standard)
}

pub fn template_for(id: &str, geometry: &Geometry) -> Result<String, Error> {
    let nominal = standard(id)?;
    let layout = layouts::find(nominal.id, geometry).ok_or_else(|| {
        Error::new(
            code::UNSUPPORTED,
            format!(
                "Speaker geometry '{}' is unavailable for {id}",
                geometry.name()
            ),
            "speaker geometry",
        )
    })?;
    let speakers = layout
        .speakers
        .iter()
        .filter(|s| !s.is_lfe)
        .map(|s| {
            Value::Object(Map::from([
                ("label".into(), s.label.into()),
                ("azimuth".into(), s.azimuth.into()),
                ("elevation".into(), s.elevation.into()),
            ]))
        })
        .collect();
    Ok(mradm_json::dump(
        &Value::Object(Map::from([
            ("schema".into(), SCHEMA.into()),
            ("output_layout".into(), id.into()),
            ("speakers".into(), Value::Array(speakers)),
        ])),
        Some(2),
    ))
}
