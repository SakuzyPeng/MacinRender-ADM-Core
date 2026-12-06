//! Per-source gains on the two room sends. Parsed on the control thread.
use crate::{Error, Result};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gains {
    pub early: f32,
    pub late: f32,
}
impl Default for Gains {
    fn default() -> Self {
        Self {
            early: 1.,
            late: 1.,
        }
    }
}

#[derive(Default, Debug, PartialEq)]
pub struct SourceLevels(BTreeMap<u64, Gains>);

pub const MAX_JSON_BYTES: usize = 1024 * 1024;
impl SourceLevels {
    /// Each entry has a stable source ID and at least one linear gain (0 = mute).
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let invalid = || {
            Error::InvalidArgument(
                "Invalid ROOM source levels: expected an array of unique IDs with early_gain or late_send_gain in [0,2]",
            )
        };
        if bytes.len() > MAX_JSON_BYTES {
            return Err(Error::InvalidArgument("ROOM source levels exceed 1 MiB"));
        }
        let value: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        let mut levels = BTreeMap::new();
        for entry in value.as_array().ok_or_else(invalid)? {
            let object = entry.as_object().ok_or_else(invalid)?;
            if object.len() < 2
                || object
                    .keys()
                    .any(|k| !matches!(k.as_str(), "id" | "early_gain" | "late_send_gain"))
            {
                return Err(invalid());
            }
            let id = entry["id"].as_u64().ok_or_else(invalid)?;
            let gain = |key: &str| match object.get(key) {
                None => Ok(1.),
                Some(v) => v
                    .as_f64()
                    .filter(|g| (0.0..=2.0).contains(g))
                    .map(|g| g.abs() as f32)
                    .ok_or_else(invalid),
            };
            let gains = Gains {
                early: gain("early_gain")?,
                late: gain("late_send_gain")?,
            };
            if levels.insert(id, gains).is_some() {
                return Err(invalid());
            }
        }
        levels.retain(|_, gains| *gains != Gains::default());
        Ok(Self(levels))
    }

    pub fn get(&self, id: u64) -> Gains {
        self.0.get(&id).copied().unwrap_or_default()
    }

    pub(super) fn independent(&self) -> bool {
        self.0.values().any(|g| g.early != g.late)
    }

    pub(super) fn cache_key(&self) -> Vec<(u64, u32, u32)> {
        self.0
            .iter()
            .map(|(&id, g)| (id, g.early.to_bits(), g.late.to_bits()))
            .collect()
    }

    pub fn json(&self) -> Value {
        Value::Array(
            self.0
                .iter()
                .map(|(&id, g)| {
                    json!({
                        "id":id, "early_gain":g.early, "late_send_gain":g.late
                    })
                })
                .collect(),
        )
    }
}
