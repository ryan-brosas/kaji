//! The approved transport is bound to the session and never supplied by a model.
use super::{Error, Url};

pub(super) fn proxy(raw: &str) -> Result<Url, Error> {
    let url = Url::parse(raw).map_err(|_| Error::Denied)?;
    if url.scheme() != "http"
        || url.as_str() != "http://proxy:8080/"
            && !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Denied);
    }
    Ok(url)
}
