//! Newer keys than the ones that came with this Krabb. Sigstore signs each list of its own keys
//! with the ones before, so whoever starts from an old list can still trust the newest.

use std::pin::pin;
use std::task::{Context, Poll, Waker};

use jiff::Timestamp;
use sigstore_tuf::transport::FetchFuture;
use sigstore_tuf::{Error, Repository, Updater, UpdaterConfig};

use crate::{Keys, provider};

/// Who could sign the lists when this Krabb was built.
const ROOT: &[u8] = include_bytes!("../keys/root.json");

/// The list of keys among everything that Sigstore publishes there.
const LIST: &str = "trusted_root.json";

const MAX_LIST_BYTES: u64 = 1024 * 1024;

/// Where the lists come from. Nothing of it is trusted.
pub trait Source: Send + Sync + 'static {
    /// The file at a path below <https://tuf-repo-cdn.sigstore.dev>, or none when it is not there.
    ///
    /// # Errors
    ///
    /// Fails when nobody can tell, or when it is larger than the limit in bytes.
    fn get(&self, path: &str, limit: u64) -> Result<Option<Vec<u8>>, String>;
}

impl Keys {
    /// The newest keys that Sigstore publishes.
    ///
    /// # Errors
    ///
    /// Fails when they cannot be fetched, are out of date, or are not from Sigstore.
    pub fn newest(source: impl Source) -> Result<Self, String> {
        Self::newest_from(source, ROOT, Timestamp::now())
    }

    #[doc(hidden)]
    pub fn newest_from(source: impl Source, root: &[u8], now: Timestamp) -> Result<Self, String> {
        provider::install();

        let mut limits = UpdaterConfig::default();

        limits.target_max_length = MAX_LIST_BYTES;

        let list = finished(async {
            let mut updater = Updater::new(Files(source), root)?.with_config(limits);

            updater.refresh(now).await?;
            updater.get_target(LIST, now).await
        })
        .map_err(|error| error.to_string())?;

        let list = String::from_utf8(list).map_err(|_| "the list of keys is no text".to_owned())?;

        Self::read(&list).map_err(|error| error.to_string())
    }
}

struct Files<S>(S);

impl<S: Source> Files<S> {
    fn fetch(&self, path: &str, limit: u64) -> FetchFuture<'static> {
        let found = match self.0.get(path, limit) {
            Ok(Some(bytes)) if bytes.len() as u64 > limit => {
                Err(Error::transport("it is too large"))
            }

            Ok(found) => Ok(found),
            Err(why) => Err(Error::transport(why)),
        };

        Box::pin(std::future::ready(found))
    }
}

impl<S: Source> Repository for Files<S> {
    fn fetch_metadata<'a>(&'a self, name: &'a str, limit: u64) -> FetchFuture<'a> {
        self.fetch(name, limit)
    }

    fn fetch_target<'a>(&'a self, path: &'a str, limit: u64) -> FetchFuture<'a> {
        self.fetch(&format!("targets/{path}"), limit)
    }
}

/// The result of WORK, which never waits, because a source answers before it returns.
fn finished<T>(work: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    match pin!(work).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(result) => result,
        Poll::Pending => Err(Error::transport("it waits for something else")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nothing;

    impl Source for Nothing {
        fn get(&self, path: &str, _limit: u64) -> Result<Option<Vec<u8>>, String> {
            if path.ends_with("root.json") { Ok(None) } else { Err(format!("asked for {path}")) }
        }
    }

    #[test]
    fn the_root_in_krabb_is_one_that_can_be_followed() {
        let then = "2026-12-25T00:00:00Z".parse().unwrap();
        let error = Keys::newest_from(Nothing, ROOT, then).unwrap_err();

        assert!(error.contains("asked for timestamp.json"), "{error}");
    }
}
