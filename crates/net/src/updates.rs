//! What the updater may reach. It has its own requests, and these rules go into them.

use crate::web;
use reqwest::{header::ACCEPT, redirect::Policy, Client, ClientBuilder};
use serde_json::Value;
use std::{io, time::Duration};
use url::Url;

/// The releases of Heron, and nothing else on GitHub.
const RELEASES: &str = "/XrxcGH/Heron/releases/";
/// Where GitHub sends a download on to.
const FILES: &[&str] = &["release-assets.githubusercontent.com", "objects.githubusercontent.com"];
const REDIRECTS: usize = 5;
/// A download that brings nothing for this long has broken off.
const SILENCE: Duration = Duration::from_secs(30);
/// The most bytes of a list. A real one has about one thousand.
const LIST: usize = 64 * 1024;

/// Whether an address is one that a release can start from.
pub fn is_release(address: &Url) -> bool {
    is_plain_https(address) && address.host_str() == Some("github.com") && address.path().starts_with(RELEASES)
}

fn is_plain_https(address: &Url) -> bool {
    let nobody = address.username().is_empty() && address.password().is_none();
    address.scheme() == "https" && address.port().is_none() && nobody
}

/// Whether the updater may ask an address at all, also after a redirect.
pub fn is_from_github(address: &Url) -> bool {
    is_release(address) || (is_plain_https(address) && address.host_str().is_some_and(|host| FILES.contains(&host)))
}

/// Requests that check certificates as the rest of Heron does, follow only redirects that `allowed` accepts, and say only that they
/// come from Heron.
pub fn update_client(start: ClientBuilder, allowed: fn(&Url) -> bool) -> ClientBuilder {
    web::with_roots(start)
        .user_agent("Heron")
        .read_timeout(SILENCE)
        .referer(false)
        .redirect(Policy::custom(move |next| {
            if next.previous().len() > REDIRECTS || !allowed(next.url()) {
                return next.error(io::Error::other("the update was passed on to another place"));
            }
            next.follow()
        }))
}

/// The list that names the newest version. `None` when it does not arrive in time, is far too long, or cannot be read.
pub async fn list(address: &Url, allowed: fn(&Url) -> bool, time: Duration) -> Option<Value> {
    let client = update_client(Client::builder(), allowed).timeout(time).build().ok()?;
    let request = client.get(address.clone()).header(ACCEPT, "application/json");
    let answer = request.send().await.ok()?;
    answer.status().is_success().then_some(())?;
    serde_json::from_str(&web::read(answer, LIST).await?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_releases_of_heron_are_allowed() {
        let is = |address: &str| {
            let address = Url::parse(address).unwrap();
            (is_release(&address), is_from_github(&address))
        };
        for address in [
            "https://github.com/XrxcGH/Heron/releases/latest/download/latest.json",
            "https://github.com:443/XrxcGH/Heron/releases/download/v1/Heron.exe",
        ] {
            assert_eq!(is(address), (true, true), "{address}");
        }
        assert_eq!(
            is("https://release-assets.githubusercontent.com/github-production-release-asset/1/2?sp=r"),
            (false, true)
        );
        for address in [
            "http://github.com/XrxcGH/Heron/releases/download/v1/Heron.exe",
            "https://github.com/XrxcGH/Heron/releases/../../other/x/releases/a.exe",
            "https://github.com/XrxcGH/Heron/releases/%2e%2e/%2e%2e/other/a.exe",
            "https://github.com/XrxcGH/Heron/raw/main/a.exe",
            "https://github.com/other/Heron/releases/download/v1/Heron.exe",
            "https://github.com.example.net/XrxcGH/Heron/releases/a.exe",
            "https://github.com:8443/XrxcGH/Heron/releases/a.exe",
            "https://raw.githubusercontent.com/XrxcGH/Heron/releases/a.exe",
            "http://release-assets.githubusercontent.com/1",
            "file:///c:/XrxcGH/Heron/releases/a.exe",
        ] {
            assert_eq!(is(address), (false, false), "{address}");
        }
        let mut named = Url::parse("https://github.com/XrxcGH/Heron/releases/a.exe").unwrap();
        assert!(is_release(&named));
        named.set_username("ana").unwrap();
        assert!(!is_release(&named));
        named.set_username("").unwrap();
        named.set_password(Some("secret")).unwrap();
        assert!(!is_release(&named));
    }
}
