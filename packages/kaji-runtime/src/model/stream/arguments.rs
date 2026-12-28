use crate::json::unique;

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
