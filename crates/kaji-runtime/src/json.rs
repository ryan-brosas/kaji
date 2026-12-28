//! Check object shape and duplicate keys before a schema decoder can collapse
//! them into a map. Escaped and literal keys have the same decoded identity.
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use std::{collections::HashSet, fmt};

pub(crate) fn unique(raw: &str) -> bool {
    let mut decoder = serde_json::Deserializer::from_str(raw);
    decoder.deserialize_map(Check(usize::MAX)).is_ok() && decoder.end().is_ok()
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

struct Check(usize);

// JSONC has its own decoder. Check the same key rule before it can merge
// duplicate entries, with a separate depth limit for client snapshots.
#[cfg(feature = "profiles")]
pub(crate) struct Checked;
#[cfg(feature = "profiles")]
impl<'de> serde::Deserialize<'de> for Checked {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_map(Check(48))?;
        Ok(Self)
    }
}

impl<'de> DeserializeSeed<'de> for Check {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        if self.0 == 0 {
            return Err(serde::de::Error::custom("nesting limit"));
        }
        d.deserialize_any(Check(self.0 - 1))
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
            if !seen.insert(key) {
                return Err(serde::de::Error::custom("duplicate key"));
            }
            map.next_value_seed(Check(self.0))?;
        }
        Ok(())
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<(), S::Error> {
        while seq.next_element_seed(Check(self.0))?.is_some() {}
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
