//! Downloads the pictures that a message shows. The sender chose the addresses, so each one is treated as an attack.

use reqwest::{
    dns::{Addrs, Name, Resolve, Resolving},
    header::ACCEPT,
    redirect::Policy,
    Certificate, Client,
};
use std::{
    error::Error,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{select, sync::Semaphore, time::timeout};
use url::{Host, Url};

const MOST_BYTES: usize = 20 << 20;
const LONGEST: Duration = Duration::from_secs(20);
const REDIRECTS: usize = 5;
const AT_ONCE: usize = 8;
/// So that a slow server in one message leaves turns for the pictures of another.
const AT_ONCE_FOR_ONE: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// Found from the bytes, not from what the server says.
    pub kind: &'static str,
    pub bytes: Vec<u8>,
}

impl Picture {
    /// `None` if the bytes are not a picture.
    pub fn from_bytes(bytes: Vec<u8>) -> Option<Picture> {
        kind(&bytes).map(|kind| Picture { kind, bytes })
    }
}

/// These never hold the address, because errors end up in logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("the address is not on the web")]
    Address,
    #[error("the address leads to a private network")]
    Private,
    #[error("the picture redirects too often")]
    Redirects,
    #[error("this is not a picture")]
    NotPicture,
    #[error("the picture is too large")]
    TooLarge,
    #[error("the picture takes too long")]
    TooSlow,
    #[error("the message is closed")]
    Closed,
    #[error("the picture cannot be downloaded")]
    Failed,
}

#[derive(Clone, Copy)]
struct Limits {
    public: fn(IpAddr) -> bool,
    bytes: usize,
    time: Duration,
}

/// The downloads of one message.
pub struct Batch {
    turn: Semaphore,
    /// Has no turns to give. It only tells when the message is closed.
    open: Semaphore,
}

impl Default for Batch {
    fn default() -> Batch {
        Batch {
            turn: Semaphore::new(AT_ONCE_FOR_ONE),
            open: Semaphore::new(0),
        }
    }
}

impl Batch {
    /// Stops the downloads that run, and those that wait.
    pub fn close(&self) {
        self.open.close();
    }
}

pub struct Pictures {
    client: Client,
    limits: Limits,
    /// A message can hold a thousand pictures.
    turn: Semaphore,
}

impl Pictures {
    pub fn new() -> Result<Pictures, Refused> {
        let limits = Limits {
            public,
            bytes: MOST_BYTES,
            time: LONGEST,
        };
        Pictures::with(limits, Arc::new(System))
    }

    fn with(limits: Limits, names: Arc<dyn Names>) -> Result<Pictures, Refused> {
        let own = || webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter();
        let computer = rustls_native_certs::load_native_certs().certs;
        // One that cannot be read must not cost the person all pictures.
        let client = Pictures::client(limits, names.clone(), own().chain(&computer))
            .or_else(|_| Pictures::client(limits, names, own()))
            .map_err(|_| Refused::Failed)?;
        Ok(Pictures {
            client,
            limits,
            turn: Semaphore::new(AT_ONCE),
        })
    }

    fn client(
        limits: Limits,
        names: Arc<dyn Names>,
        roots: impl Iterator<Item = impl AsRef<[u8]>>,
    ) -> reqwest::Result<Client> {
        let roots: Vec<_> = roots
            .map(|root| Certificate::from_der(root.as_ref()))
            .collect::<Result<_, _>>()?;
        Client::builder()
            // Windows would ask any address that a certificate names, also in a private network, while it checks the certificate.
            .tls_certs_only(roots)
            // A proxy would look up the name itself, and Heron could not check where it leads.
            .no_proxy()
            .referer(false)
            // Some servers refuse a request without one. It says nothing about the reader.
            .user_agent("Mozilla/5.0")
            .dns_resolver(Arc::new(Checked {
                public: limits.public,
                names,
            }))
            .redirect(Policy::custom(move |next| {
                if next.previous().len() > REDIRECTS {
                    return next.error(Refused::Redirects);
                }
                match check(next.url(), limits.public) {
                    Ok(()) => next.follow(),
                    Err(refused) => next.error(refused),
                }
            }))
            .build()
    }

    pub async fn fetch(&self, address: &Url, batch: &Batch) -> Result<Picture, Refused> {
        select! {
            biased;
            _ = batch.open.acquire() => Err(Refused::Closed),
            picture = self.fetch_in_turn(address, batch) => picture,
        }
    }

    async fn fetch_in_turn(&self, address: &Url, batch: &Batch) -> Result<Picture, Refused> {
        check(address, self.limits.public)?;
        let _own = batch.turn.acquire().await.map_err(|_| Refused::Failed)?;
        let _turn = self.turn.acquire().await.map_err(|_| Refused::Failed)?;
        // For all of it, so a server that sends one byte at a time is cut off too.
        timeout(self.limits.time, self.download(address))
            .await
            .map_err(|_| Refused::TooSlow)?
    }

    async fn download(&self, address: &Url) -> Result<Picture, Refused> {
        let request = self
            .client
            .get(address.clone())
            .header(ACCEPT, "image/avif,image/webp,image/png,image/*;q=0.8");
        let mut answer = request.send().await.map_err(why)?;
        if !answer.status().is_success() {
            return Err(Refused::Failed);
        }
        let most = self.limits.bytes;
        if answer.content_length().is_some_and(|length| length > most as u64) {
            return Err(Refused::TooLarge);
        }
        let mut bytes: Vec<u8> = vec![];
        while let Some(more) = answer.chunk().await.map_err(why)? {
            if bytes.len() + more.len() > most {
                return Err(Refused::TooLarge);
            }
            bytes.extend_from_slice(&more);
            // No need to download the rest of a film.
            if bytes.len() >= 32 && kind(&bytes).is_none() {
                return Err(Refused::NotPicture);
            }
        }
        Picture::from_bytes(bytes).ok_or(Refused::NotPicture)
    }
}

/// The reason that Heron's own checks gave, from inside the error of the library.
fn why(error: reqwest::Error) -> Refused {
    let mut inside: Option<&(dyn Error + 'static)> = Some(&error);
    while let Some(error) = inside {
        if let Some(refused) = error.downcast_ref::<Refused>() {
            return *refused;
        }
        inside = error.source();
    }
    Refused::Failed
}

/// Checks an address before it is used. A name is checked when it is looked up, and an address in numbers never is.
fn check(address: &Url, public: fn(IpAddr) -> bool) -> Result<(), Refused> {
    if !matches!(address.scheme(), "http" | "https") {
        return Err(Refused::Address);
    }
    let ip: IpAddr = match address.host().ok_or(Refused::Address)? {
        Host::Domain(_) => return Ok(()),
        Host::Ipv4(ip) => ip.into(),
        Host::Ipv6(ip) => ip.into(),
    };
    public(ip).then_some(()).ok_or(Refused::Private)
}

trait Names: Send + Sync + 'static {
    fn look_up(&self, name: String) -> Resolving;
}

struct System;

impl Names for System {
    fn look_up(&self, name: String) -> Resolving {
        Box::pin(async move {
            let found: Vec<_> = tokio::net::lookup_host((name, 0)).await?.collect();
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// Looks up a name, and passes on only public addresses. The connection uses exactly these, so a name cannot change in between.
struct Checked {
    public: fn(IpAddr) -> bool,
    names: Arc<dyn Names>,
}

impl Resolve for Checked {
    fn resolve(&self, name: Name) -> Resolving {
        let (public, names) = (self.public, self.names.clone());
        Box::pin(async move {
            let found: Vec<SocketAddr> = names.look_up(name.as_str().to_string()).await?.collect();
            if found.is_empty() {
                return Err(io::Error::from(io::ErrorKind::NotFound).into());
            }
            // A name that leads to both is an attack too.
            if found.iter().any(|address| !public(address.ip())) {
                return Err(Refused::Private.into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// Whether an address belongs to the public internet, and not to this computer, its network, or a special use.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    !matches!(
        ip.octets(),
        [0 | 10 | 127 | 224.., ..]
            | [100, 64..=127, ..]
            | [172, 16..=31, ..]
            | [169, 254, ..]
            | [192, 168, ..]
            | [198, 18 | 19, ..]
            | [192, 0, 0 | 2, _]
            | [192, 88, 99, _]
            | [198, 51, 100, _]
            | [203, 0, 113, _]
    )
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let parts = ip.segments();
    let inside = |high: u16, low: u16| public_v4(Ipv4Addr::from((u32::from(high) << 16) | u32::from(low)));
    match parts {
        // An older address in a newer one. Some networks give these out for every server.
        [0, 0, 0, 0, 0, 0xffff, high, low] | [0x64, 0xff9b, 0, 0, 0, 0, high, low] => inside(high, low),
        [0x2002, high, low, ..] => inside(high, low),
        // Tunnels and other special uses, and examples.
        [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x3fff, 0..=0xfff, ..] => false,
        [0x2000..=0x3fff, ..] => true,
        _ => false,
    }
}

/// What kind of picture the bytes are. SVG is not among them, because it is a document that can hold scripts.
fn kind(bytes: &[u8]) -> Option<&'static str> {
    let brand = bytes.get(4..8).filter(|mark| mark == b"ftyp").and(bytes.get(8..12));
    match bytes {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        [b'B', b'M', _, _, _, _, 0, 0, 0, 0, ..] => Some("image/bmp"),
        [0, 0, 1, 0, count, 0, ..] if *count > 0 => Some("image/x-icon"),
        _ if matches!(brand, Some(b"avif" | b"avis")) => Some("image/avif"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    const GIF: &[u8] = b"GIF89a\x01\0\x01\0\0\0\0;";

    /// A server on this computer that gives the same answer to everyone, and what it was asked.
    async fn server(answer: Vec<u8>, hold: bool) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(Mutex::new(vec![]));
        let log = asked.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (answer, log) = (answer.clone(), log.clone());
                tokio::spawn(async move {
                    let mut request = vec![0; 4096];
                    let length = stream.read(&mut request).await.unwrap_or(0);
                    log.lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&request[..length]).into_owned());
                    let _ = stream.write_all(&answer).await;
                    if hold {
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                });
            }
        });
        (port, asked)
    }

    fn answer(head: &str, body: &[u8]) -> Vec<u8> {
        let mut all = format!(
            "HTTP/1.1 {head}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        all.extend(body);
        all
    }

    /// Each lookup gives the next address, and the last one again after that.
    struct Made(Vec<&'static str>, AtomicUsize);

    impl Names for Made {
        fn look_up(&self, _name: String) -> Resolving {
            let place = self.1.fetch_add(1, Ordering::SeqCst).min(self.0.len() - 1);
            let found: Vec<_> = self.0[place]
                .split(' ')
                .map(|ip| SocketAddr::new(ip.parse().unwrap(), 0))
                .collect();
            Box::pin(async move { Ok(Box::new(found.into_iter()) as Addrs) })
        }
    }

    /// Counts 127.0.0.1 as public, so the tests need no network. 127.0.0.2 stands for a private one.
    fn pictures(names: &[&'static str]) -> Pictures {
        let limits = Limits {
            public: |ip| ip == IpAddr::from([127, 0, 0, 1]),
            bytes: 1000,
            time: Duration::from_millis(1500),
        };
        Pictures::with(limits, Arc::new(Made(names.to_vec(), AtomicUsize::new(0)))).unwrap()
    }

    async fn get(pictures: &Pictures, address: String) -> Result<Picture, Refused> {
        pictures.fetch(&Url::parse(&address).unwrap(), &Batch::default()).await
    }

    #[tokio::test]
    async fn a_picture_arrives_and_the_request_says_nothing_about_the_reader() {
        let (port, asked) = server(
            answer("200 OK\r\nContent-Type: text/html\r\nSet-Cookie: a=b", GIF),
            false,
        )
        .await;
        let pictures = pictures(&["127.0.0.1"]);
        for _ in 0..2 {
            let picture = get(&pictures, format!("http://shop.example:{port}/a.gif?b=1"))
                .await
                .unwrap();
            assert_eq!((picture.kind, &picture.bytes[..]), ("image/gif", GIF));
        }
        for request in asked.lock().unwrap().iter() {
            let mut lines: Vec<_> = request.trim_end().lines().map(str::to_lowercase).collect();
            assert_eq!(lines.remove(0), "get /a.gif?b=1 http/1.1");
            let names: Vec<_> = lines.iter().map(|line| line.split(':').next().unwrap()).collect();
            assert_eq!(names, ["accept", "user-agent", "host"], "{request}");
        }
        assert_eq!(asked.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_private_network_is_never_reached() {
        let (port, asked) = server(answer("200 OK", GIF), false).await;
        for names in ["127.0.0.2", "127.0.0.1 127.0.0.2", "::1"] {
            let result = get(&pictures(&[names]), format!("http://shop.example:{port}/")).await;
            assert_eq!(result, Err(Refused::Private), "{names}");
        }
        // Public when it is checked, and private when it is used.
        let changing = pictures(&["127.0.0.1", "127.0.0.2"]);
        assert!(get(&changing, format!("http://shop.example:{port}/")).await.is_ok());
        assert_eq!(
            get(&changing, format!("http://shop.example:{port}/")).await,
            Err(Refused::Private)
        );
        assert_eq!(asked.lock().unwrap().len(), 1);
        let real = Pictures::new().unwrap();
        // Every way to write 127.0.0.1 that a browser understands.
        for host in [
            "127.0.0.1",
            "2130706433",
            "0x7f.1",
            "017700000001",
            "[::1]",
            "[::ffff:127.0.0.1]",
            "localhost",
            "a.localhost",
        ] {
            let result = get(&real, format!("http://{host}:{port}/")).await;
            assert!(
                matches!(result, Err(Refused::Private | Refused::Failed)),
                "{host}: {result:?}"
            );
        }
        assert_eq!(asked.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn each_redirect_is_checked() {
        let (secret, asked) = server(answer("200 OK", GIF), false).await;
        for (to, expected) in [
            (format!("http://127.0.0.2:{secret}/"), Refused::Private),
            (format!("http://router.example:{secret}/"), Refused::Private),
        ] {
            let (port, _) = server(answer(&format!("302 Found\r\nLocation: {to}"), b""), false).await;
            let result = get(
                &pictures(&["127.0.0.1", "127.0.0.2"]),
                format!("http://shop.example:{port}/"),
            )
            .await;
            assert_eq!(result, Err(expected), "{to}");
        }
        for to in ["file:///c:/windows/win.ini", "ftp://shop.example/a.gif"] {
            let (port, _) = server(answer(&format!("302 Found\r\nLocation: {to}"), b""), false).await;
            let result = get(&pictures(&["127.0.0.1"]), format!("http://shop.example:{port}/")).await;
            assert!(
                matches!(result, Err(Refused::Address | Refused::Failed)),
                "{to}: {result:?}"
            );
        }
        assert_eq!(asked.lock().unwrap().len(), 0);
        let (port, _) = server(
            answer(&format!("302 Found\r\nLocation: http://cdn.example:{secret}/"), b""),
            false,
        )
        .await;
        assert!(get(&pictures(&["127.0.0.1"]), format!("http://shop.example:{port}/"))
            .await
            .is_ok());
        assert!(!asked.lock().unwrap()[0].to_lowercase().contains("referer"));
        let (port, asked) = server(answer("302 Found\r\nLocation: /again", b""), false).await;
        let result = get(&pictures(&["127.0.0.1"]), format!("http://shop.example:{port}/")).await;
        assert_eq!(
            (result, asked.lock().unwrap().len()),
            (Err(Refused::Redirects), REDIRECTS + 1)
        );
    }

    #[tokio::test]
    async fn only_pictures_of_a_fair_size_arrive() {
        let page = "<html><body>Sign in to this network, please</body></html>";
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><script/></svg>";
        let large = [GIF, &[0; 1000]].concat();
        let mut endless = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        endless.extend(&large);
        let mut lying = b"HTTP/1.1 200 OK\r\nContent-Length: 99999\r\n\r\n".to_vec();
        lying.extend(GIF);
        for (answer, hold, expected) in [
            (
                answer("200 OK\r\nContent-Type: image/png", page.as_bytes()),
                false,
                Refused::NotPicture,
            ),
            (
                answer("200 OK\r\nContent-Type: image/svg+xml", svg.as_bytes()),
                false,
                Refused::NotPicture,
            ),
            (answer("200 OK", b""), false, Refused::NotPicture),
            (answer("404 Not Found", GIF), false, Refused::Failed),
            (answer("200 OK", &large), false, Refused::TooLarge),
            (endless, true, Refused::TooLarge),
            (lying, true, Refused::TooLarge),
            (
                b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\nGIF89a".to_vec(),
                true,
                Refused::TooSlow,
            ),
            (vec![], true, Refused::TooSlow),
            (vec![], false, Refused::Failed),
        ] {
            let about = String::from_utf8_lossy(&answer[..answer.len().min(80)]).into_owned();
            let (port, _) = server(answer, hold).await;
            let result = get(&pictures(&["127.0.0.1"]), format!("http://shop.example:{port}/")).await;
            assert_eq!(result, Err(expected), "{about}");
        }
        let result = get(&pictures(&["127.0.0.1"]), "data:image/gif;base64,R0lGODlh".into()).await;
        assert_eq!(result, Err(Refused::Address));
    }

    // Windows would hold one thread while it asks.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_certificate_cannot_make_windows_ask_an_address() {
        let (router, asked) = server(answer("200 OK", b"x"), false).await;
        let issuer = format!("http://127.0.0.1:{router}/restart");
        // Authority Information Access (1.3.6.1.5.5.7.1.1): the issuer (1.3.6.1.5.5.7.48.2) is at this address.
        let id = [6, 8, 0x2b, 6, 1, 5, 5, 7, 0x30, 2, 0x86, issuer.len() as u8];
        let inner = [&id[..], issuer.as_bytes()].concat();
        let list = [&[0x30, inner.len() as u8 + 2, 0x30, inner.len() as u8][..], &inner].concat();
        let mut leaf = rcgen::CertificateParams::new(vec!["shop.example".into()]).unwrap();
        leaf.custom_extensions = vec![rcgen::CustomExtension::from_oid_content(
            &[1, 3, 6, 1, 5, 5, 7, 1, 1],
            list,
        )];
        let [ca_key, key] = [(); 2].map(|_| rcgen::KeyPair::generate().unwrap());
        let mut ca = rcgen::CertificateParams::new(vec![]).unwrap();
        ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca.distinguished_name
            .push(rcgen::DnType::CommonName, "Heron test issuer");
        let leaf = leaf.signed_by(&key, &rcgen::Issuer::new(ca, ca_key)).unwrap();
        let config =
            rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![leaf.der().clone()], key.serialize_der().try_into().unwrap())
                .unwrap();
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let came = Arc::new(AtomicUsize::new(0));
        let count = came.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                let _ = tls.accept(stream).await;
            }
        });
        let result = get(&pictures(&["127.0.0.1"]), format!("https://shop.example:{port}/a.gif")).await;
        assert_eq!((result, came.load(Ordering::SeqCst)), (Err(Refused::Failed), 1));
        assert_eq!(asked.lock().unwrap()[..], [""; 0]);
    }

    #[test]
    fn a_proxy_is_never_asked() {
        let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        proxy.set_nonblocking(true).unwrap();
        let address = format!("http://{}", proxy.local_addr().unwrap());
        // The variables count for a whole process, so another one runs the ordinary test.
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("a_picture_arrives")
            .envs(["HTTP_PROXY", "http_proxy", "ALL_PROXY"].map(|name| (name, &address)))
            .env_remove("NO_PROXY")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&result.stdout);
        assert!(result.status.success() && said.contains("1 passed"), "{said}");
        assert!(proxy.accept().is_err());
    }

    #[tokio::test]
    async fn a_closed_message_stops_its_downloads_and_leaves_turns_for_another() {
        let (slow, asked) = server(vec![], true).await;
        let (port, _) = server(answer("200 OK", GIF), false).await;
        let mut all = pictures(&["127.0.0.1"]);
        all.limits.time = Duration::from_secs(60);
        let all = Arc::new(all);
        let batch = Arc::new(Batch::default());
        let address = Url::parse(&format!("http://shop.example:{slow}/")).unwrap();
        let running: Vec<_> = (0..20)
            .map(|_| {
                let (all, batch, address) = (all.clone(), batch.clone(), address.clone());
                tokio::spawn(async move { all.fetch(&address, &batch).await })
            })
            .collect();
        while asked.lock().unwrap().len() < AT_ONCE_FOR_ONE {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // While the first message still waits for its server.
        let other = timeout(
            Duration::from_secs(5),
            get(&all, format!("http://shop.example:{port}/")),
        )
        .await;
        assert!(other.unwrap().is_ok());
        batch.close();
        for one in running {
            let result = timeout(Duration::from_secs(5), one).await.unwrap().unwrap();
            assert_eq!(result, Err(Refused::Closed));
        }
        assert_eq!(asked.lock().unwrap().len(), AT_ONCE_FOR_ONE);
        assert_eq!(all.fetch(&address, &batch).await, Err(Refused::Closed));
    }

    #[test]
    fn special_addresses_are_not_public() {
        let is = |ip: &str| public(ip.parse().unwrap());
        for ip in [
            "8.8.8.8",
            "1.1.1.1",
            "172.15.0.1",
            "172.32.0.1",
            "100.63.0.1",
            "100.128.0.1",
            "192.0.1.1",
            "223.255.255.255",
            "2606:4700::1",
            "2a00:1450::1",
            "2001:4860::1",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2002:808:808::1",
        ] {
            assert!(is(ip), "{ip}");
        }
        for ip in [
            "0.0.0.0",
            "10.1.2.3",
            "127.0.0.1",
            "127.255.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "100.64.0.1",
            "192.0.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::127.0.0.1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.1",
            "64:ff9b::a00:1",
            "64:ff9b:1::1",
            "fe80::1",
            "fec0::1",
            "fc00::1",
            "fd12::1",
            "ff02::1",
            "2001::1",
            "2001:db8::1",
            "2002:7f00:1::1",
            "2002:c0a8:101::1",
            "3fff::1",
            "100::1",
            "5f00::1",
        ] {
            assert!(!is(ip), "{ip}");
        }
    }

    #[test]
    fn pictures_are_known_by_their_first_bytes() {
        for (bytes, expected) in [
            (&b"\x89PNG\r\n\x1a\n"[..], Some("image/png")),
            (b"\xff\xd8\xff\xe0", Some("image/jpeg")),
            (b"RIFF\x10\0\0\0WEBPVP8 ", Some("image/webp")),
            (b"\0\0\0\x1cftypavif\0\0", Some("image/avif")),
            (b"\0\0\0\x1cftypisom\0\0", None),
            (b"BM\x10\0\0\0\0\0\0\0\x36", Some("image/bmp")),
            (b"BMW is a car maker", None),
            (b"\0\0\x01\0\x01\0\x10\x10", Some("image/x-icon")),
            (b"RIFF\x10\0\0\0WAVEfmt ", None),
            (b"<?xml version='1.0'?><svg/>", None),
            (b"%PDF-1.7", None),
        ] {
            assert_eq!(kind(bytes), expected, "{}", String::from_utf8_lossy(bytes));
        }
    }
}
