//! Check object shape and duplicate keys before a schema decoder can collapse
//! them into a map. Escaped and literal keys have the same decoded identity.
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use std::{collections::HashSet, fmt};

fn unique(raw: &str) -> bool {
    let mut decoder = serde_json::Deserializer::from_str(raw);
    decoder.deserialize_map(Check).is_ok() && decoder.end().is_ok()
}

/// Decode a JSON object only when every key at every level is unambiguous.
/// Callers bound frame sizes before invoking this function.
#[cfg(feature = "guest")]
pub fn decode_object(bytes: &[u8]) -> Option<serde_json::Value> {
    let raw = str::from_utf8(bytes).ok()?;
    if !unique(raw) {
        return None;
    }
    serde_json::from_str(raw).ok()
}

pub(super) fn valid(name: &str, raw: &str) -> bool {
    if !unique(raw) {
        return false;
    }
    if name == "fabric_exec" {
        #[derive(serde::Deserialize)]
        struct Program {
            source: String,
        }
        return serde_json::from_str::<Program>(raw).is_ok_and(|p| p.source.len() <= 8192);
    }
    true
}

struct Check;

impl<'de> DeserializeSeed<'de> for Check {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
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
            map.next_value_seed(Check)?;
        }
        Ok(())
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<(), S::Error> {
        while seq.next_element_seed(Check)?.is_some() {}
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
