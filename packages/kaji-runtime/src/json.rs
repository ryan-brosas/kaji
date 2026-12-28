//! Check object shape and duplicate keys before a schema decoder can collapse
//! them into a map. Escaped and literal keys have the same decoded identity.
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use std::{collections::HashSet, fmt};

#[cfg(any(feature = "local", feature = "profiles"))]
pub(crate) fn unique(raw: &str) -> bool {
    bounded(raw, usize::MAX, usize::MAX)
}

/// Check container sizes before allocating the decoded object tree.
pub(crate) fn bounded(raw: &str, depth: usize, width: usize) -> bool {
    let mut decoder = serde_json::Deserializer::from_str(raw);
    decoder.deserialize_map(Check { depth, width }).is_ok() && decoder.end().is_ok()
}

/// Decode a JSON object only when every key at every level is unambiguous.
/// Callers bound frame sizes before invoking this function.
#[cfg(any(feature = "guest", feature = "profiles"))]
pub fn decode_object(bytes: &[u8]) -> Option<serde_json::Value> {
    let raw = str::from_utf8(bytes).ok()?;
    if !unique(raw) {
        return None;
    }
    serde_json::from_str(raw).ok()
}

#[derive(Clone, Copy)]
struct Check {
    depth: usize,
    width: usize,
}

// JSONC has its own decoder. Check the same key rule before it can merge
// duplicate entries, with a separate depth limit for client snapshots.
#[cfg(feature = "profiles")]
pub(crate) struct Checked;
#[cfg(feature = "profiles")]
impl<'de> serde::Deserialize<'de> for Checked {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_map(Check {
            depth: 48,
            width: usize::MAX,
        })?;
        Ok(Self)
    }
}

impl<'de> DeserializeSeed<'de> for Check {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        if self.depth == 0 {
            return Err(serde::de::Error::custom("nesting limit"));
        }
        d.deserialize_any(Check {
            depth: self.depth - 1,
            ..self
        })
    }
}

impl<'de> Visitor<'de> for Check {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON with unique object keys")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<(), M::Error> {
        let mut seen = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if seen.len() == self.width {
                return Err(serde::de::Error::custom("object limit"));
            }
            if !seen.insert(key) {
                return Err(serde::de::Error::custom("duplicate key"));
            }
            map.next_value_seed(self)?;
        }
        Ok(())
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<(), S::Error> {
        let mut len = 0;
        while seq.next_element_seed(self)?.is_some() {
            len += 1;
            if len > self.width {
                return Err(serde::de::Error::custom("array limit"));
            }
        }
        Ok(())
    }

    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
}
