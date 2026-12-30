//! Verified connections, and small texts from the web.

use crate::pictures::{self, Limits, System};
use reqwest::{header::CONTENT_TYPE, redirect::Policy, tls::Certificate, Client, ClientBuilder, Response};
use rustls::{pki_types::CertificateDer, ClientConfig, RootCertStore};
use std::{
    net::IpAddr,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::time::timeout;
use url::Url;
use zeroize::Zeroizing;

/// The root certificates of Mozilla and of this computer. Heron does not let Windows check a certificate, because Windows would ask any
/// address that the certificate names, also in a private network.
fn roots() -> &'static RootCertStore {
    static ROOTS: OnceLock<RootCertStore> = OnceLock::new();
    ROOTS.get_or_init(|| store().1)
}

/// Those that can be read, in both forms that the libraries want.
fn store() -> (Vec<CertificateDer<'static>>, RootCertStore) {
    usable(with_own(rustls_native_certs::load_native_certs().certs))
}

/// With those of this computer, which can hold one of a company or a virus scanner.
fn with_own(computer: Vec<CertificateDer<'static>>) -> impl Iterator<Item = CertificateDer<'static>> {
    let own = webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().cloned();
    own.chain(computer)
}

/// One that cannot be read must not cost the person the others.
pub(crate) fn usable(
    all: impl Iterator<Item = CertificateDer<'static>>,
) -> (Vec<CertificateDer<'static>>, RootCertStore) {
    let mut store = RootCertStore::empty();
    let usable = all.filter(|root| store.add(root.clone()).is_ok()).collect();
    (usable, store)
}

/// For connections to mail servers.
pub(crate) fn tls() -> Arc<ClientConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("the provider has the default versions")
        .with_root_certificates(roots().clone())
        .with_no_client_auth();
    Arc::new(config)
}

/// The start of every client for the web.
pub(crate) fn client() -> ClientBuilder {
    with_roots(Client::builder())
}

pub(crate) fn with_roots(start: ClientBuilder) -> ClientBuilder {
    static CERTIFICATES: OnceLock<Vec<Certificate>> = OnceLock::new();
    let certificates = CERTIFICATES.get_or_init(|| {
        let roots = store().0;
        roots
            .iter()
            .filter_map(|root| Certificate::from_der(root).ok())
            .collect()
    });
    start.tls_certs_only(certificates.iter().cloned())
}

/// A small text from a public address. An address with `https` never leads to one without.
pub(crate) async fn text(address: &Url, bytes: usize, time: Duration, public: fn(IpAddr) -> bool) -> Option<String> {
    let limits = Limits { public, bytes, time };
    pictures::check(address, public).ok()?;
    let work = async {
        let client = client_for(address, limits).ok()?;
        let answer = client.get(address.clone()).send().await.ok()?;
        answer.status().is_success().then_some(())?;
        read(answer, bytes).await.map(|text| text.to_string())
    };
    timeout(time, work).await.ok()?
}

/// A client that stays on verified connections if the address starts with one, also after a redirect.
fn client_for(address: &Url, limits: Limits) -> reqwest::Result<Client> {
    pictures::client(
        client().https_only(address.scheme() == "https"),
        limits,
        Arc::new(System),
    )
}

/// Sends a form, and gives the status and the text of the answer. It follows no redirect, because the form holds secrets.
///
/// Copies in this crate are wiped after use. Those that the libraries for the web and for encryption make stay in memory for a while,
/// because they offer no way to wipe them.
pub(crate) async fn post(address: &Url, mut form: Zeroizing<String>, bytes: usize) -> Option<(u16, Zeroizing<String>)> {
    let client = client().no_proxy().redirect(Policy::none()).build().ok()?;
    let request = client
        .post(address.clone())
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded");
    let answer = request.body(std::mem::take(&mut *form)).send().await.ok()?;
    Some((answer.status().as_u16(), read(answer, bytes).await?))
}

pub(crate) async fn read(mut answer: Response, most: usize) -> Option<Zeroizing<String>> {
    // All of the space at once, because a list that grows leaves copies behind.
    let mut bytes = Zeroizing::new(Vec::with_capacity(most));
    while let Some(more) = answer.chunk().await.ok()? {
        if bytes.len() + more.len() > most {
            return None;
        }
        bytes.extend_from_slice(&more);
    }
    // One wrong letter in a name must not cost the rest.
    Some(Zeroizing::new(String::from_utf8_lossy(&bytes).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    #[tokio::test]
    async fn a_text_is_small_and_public_and_stays_verified() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.read(&mut [0; 4096]).await;
                let _ = stream
                    .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nhello")
                    .await;
            }
        });
        let time = Duration::from_secs(5);
        let all: fn(IpAddr) -> bool = |_| true;
        assert_eq!(text(&address, 5, time, all).await.as_deref(), Some("hello"));
        assert_eq!(text(&address, 4, time, all).await, None);
        assert_eq!(text(&address, 5, time, pictures::public).await, None);
        // The same client is used for every redirect.
        let limits = Limits {
            public: all,
            bytes: 5,
            time,
        };
        for (start, works) in [("https://example.com/", false), ("http://example.com/", true)] {
            let client = client_for(&Url::parse(start).unwrap(), limits).unwrap();
            assert_eq!(client.get(address.clone()).send().await.is_ok(), works, "{start}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_server_is_given_up() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let start = tokio::time::Instant::now();
        assert_eq!(text(&address, 5, Duration::from_secs(8), |_| true).await, None);
        assert_eq!(start.elapsed().as_secs(), 8);
    }

    #[test]
    fn every_root_certificate_works_alone() {
        let (roots, all) = store();
        let mozilla = webpki_root_certs::TLS_SERVER_ROOT_CERTS.len();
        assert!(roots.len() >= mozilla * 9 / 10);
        // One that only this computer has.
        let company = CertificateDer::from(vec![0x30, 0]);
        let with_company: Vec<_> = with_own(vec![company.clone()]).collect();
        assert!(with_company.len() == mozilla + 1 && with_company.contains(&company));
        let computer = rustls_native_certs::load_native_certs().certs;
        assert_eq!(usable(with_own(computer)).0.len(), roots.len());
        assert!(all.len() == roots.len() && client().build().is_ok());
        let one = roots[0].clone();
        let broken = CertificateDer::from(vec![0x30, 3, 1, 1, 0]);
        let (some, store) = usable([broken.clone(), one, broken].into_iter());
        assert_eq!((some.len(), store.len()), (1, 1));
    }
}
