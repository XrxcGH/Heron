//! Finds the servers of an address, and checks that they accept a sign-in.
//!
//! Every lookup sends only the domain. The person sees the servers before a password goes to them.

mod check;
mod known;
mod published;

pub use check::{check, CheckError, Side};

use crate::web;
use check::{connect, Kind};
use hickory_resolver::{
    proto::rr::{RData, RecordType},
    TokioResolver,
};
use std::{future::Future, time::Duration};
use tokio::{join, time::timeout};
use url::{Host, Url};

/// Settings are a few kilobytes.
const MOST_BYTES: usize = 256 << 10;
const LONGEST: Duration = Duration::from_secs(8);
/// For all questions about the company that receives the mail, so the usual names still get their turn.
const LONGEST_PROVIDER: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    Tls,
    /// The connection starts without encryption, and nothing is said before that has changed.
    StartTls,
}

/// The name that the server expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Login {
    /// The whole address.
    Address,
    /// The part before the `@`.
    Name,
    /// Another one, which only the person knows.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub login: Login,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignIn {
    Password,
    /// A password for one app, which the person makes on the site of the provider.
    AppPassword,
    /// In the browser, or with an app password.
    Google,
    /// In the browser only, which Heron cannot do yet.
    Microsoft,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Servers {
    pub imap: Server,
    pub smtp: Server,
    pub sign_in: SignIn,
}

/// Where the settings come from, in the order in which Heron looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Known,
    Published,
    Database,
    Dns,
    Guessed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub servers: Servers,
    pub source: Source,
    /// Someone in between could have changed the settings, so the person has to confirm the servers.
    pub confirm: bool,
}

/// A service record: where a service of a domain is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    order: u16,
    host: String,
    port: u16,
}

/// What finding servers asks of the network.
trait Lookup: Sync {
    fn page(&self, address: Url) -> impl Future<Output = Option<String>> + Send;
    fn places(&self, service: String) -> impl Future<Output = Vec<Place>> + Send;
    /// The hosts that receive mail for a domain, the preferred one first.
    fn mail_hosts(&self, domain: String) -> impl Future<Output = Vec<String>> + Send;
    /// Whether a mail server with a valid certificate is there.
    fn answers(&self, server: Server, kind: Kind) -> impl Future<Output = bool> + Send;
}

/// Everything found in the first place that has something. Empty when the person has to type the servers.
pub async fn find_servers(address: &str) -> Vec<Found> {
    find(address, &Network).await
}

/// The domain of an address, as computers write it.
fn domain(address: &str) -> Option<String> {
    let (name, domain) = address.trim().rsplit_once('@')?;
    (!name.is_empty()).then(|| host_name(domain))?
}

/// A name with a dot in it, and not an address in numbers.
fn host_name(text: &str) -> Option<String> {
    match Host::parse(text.trim().trim_end_matches('.')).ok()? {
        Host::Domain(name) if name.contains('.') && !name.starts_with('.') => Some(name),
        _ => None,
    }
}

async fn find(address: &str, lookup: &impl Lookup) -> Vec<Found> {
    let Some(domain) = domain(address) else {
        return vec![];
    };
    let found = |servers, source, confirm| {
        vec![Found {
            servers,
            source,
            confirm,
        }]
    };
    if let Some(servers) = known::by_domain(&domain) {
        return found(servers, Source::Known, false);
    }
    if let Some((servers, confirm)) = published(&domain, &domain, lookup).await {
        return found(servers, Source::Published, confirm);
    }
    if let Some(servers) = database(&domain, &domain, lookup).await {
        return found(servers, Source::Database, false);
    }
    // Answers from DNS are not signed.
    if let Some(servers) = services(&domain, lookup).await {
        return found(servers, Source::Dns, true);
    }
    let provider = timeout(LONGEST_PROVIDER, mail_provider(&domain, lookup)).await;
    if let Ok(Some(servers)) = provider {
        return found(servers, Source::Dns, true);
    }
    match guessed(&domain, lookup).await {
        Some(servers) => found(servers, Source::Guessed, false),
        None => vec![],
    }
}

/// `person` is the domain of the address, which some files leave to be filled in.
async fn settings(address: String, person: &str, lookup: &impl Lookup) -> Option<Servers> {
    published::read(&lookup.page(Url::parse(&address).ok()?).await?, person)
}

/// What the domain itself publishes, and whether it came without a verified connection.
async fn published(domain: &str, person: &str, lookup: &impl Lookup) -> Option<(Servers, bool)> {
    let own = format!("autoconfig.{domain}/mail/config-v1.1.xml");
    let (first, second) = join!(
        settings(format!("https://{own}"), person, lookup),
        settings(
            format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml"),
            person,
            lookup
        ),
    );
    if let Some(servers) = first.or(second) {
        return Some((servers, false));
    }
    settings(format!("http://{own}"), person, lookup)
        .await
        .map(|servers| (servers, true))
}

async fn database(domain: &str, person: &str, lookup: &impl Lookup) -> Option<Servers> {
    settings(
        format!("https://autoconfig.thunderbird.net/v1.1/{domain}"),
        person,
        lookup,
    )
    .await
}

async fn services(domain: &str, lookup: &impl Lookup) -> Option<Servers> {
    let first = |name: &'static str, security| async move {
        let mut places = lookup.places(format!("{name}._tcp.{domain}.")).await;
        places.sort_by_key(|place| place.order);
        places.into_iter().find_map(|place| {
            Some(Server {
                // A dot alone says that the service is not there.
                host: host_name(&place.host)?,
                port: Some(place.port).filter(|port| *port > 0)?,
                security,
                login: Login::Address,
            })
        })
    };
    let (imaps, imap, smtps, smtp) = join!(
        first("_imaps", Security::Tls),
        first("_imap", Security::StartTls),
        first("_submissions", Security::Tls),
        first("_submission", Security::StartTls),
    );
    Some(known::whole(Servers {
        imap: imaps.or(imap)?,
        smtp: smtps.or(smtp)?,
        sign_in: SignIn::Password,
    }))
}

/// The settings of the company that receives the mail of a domain.
async fn mail_provider(domain: &str, lookup: &impl Lookup) -> Option<Servers> {
    let host = host_name(lookup.mail_hosts(format!("{domain}.")).await.first()?)?;
    if let Some(servers) = known::by_mail_host(&host) {
        return Some(servers);
    }
    // `example.net` for `mx1.mail.example.net`, and `mail.example.net` for names such as `example.co.uk`.
    let parts: Vec<&str> = host.split('.').collect();
    let mut tried = vec![domain.to_string()];
    for start in [1, parts.len().saturating_sub(3), parts.len().saturating_sub(2)] {
        let provider = parts.get(start..).unwrap_or_default().join(".");
        // Anyone can register `autoconfig.co.uk`, so an end that many owners share is never asked.
        if psl::domain_str(&provider).is_none() || tried.contains(&provider) {
            continue;
        }
        if let Some(servers) = known::by_domain(&provider) {
            return Some(servers);
        }
        if let Some((servers, _)) = published(&provider, domain, lookup).await {
            return Some(servers);
        }
        if let Some(servers) = database(&provider, domain, lookup).await {
            return Some(servers);
        }
        tried.push(provider);
    }
    None
}

/// The usual names, if a server with a valid certificate for that name is there.
async fn guessed(domain: &str, lookup: &impl Lookup) -> Option<Servers> {
    let one = |name: &'static str, (port, security): (u16, Security), kind| async move {
        let server = Server {
            host: format!("{name}.{domain}"),
            port,
            security,
            login: Login::Address,
        };
        lookup.answers(server.clone(), kind).await.then_some(server)
    };
    // All at once, because a host that never answers takes the whole time.
    let first = |[a, b]: [&'static str; 2], [tls, start]: [(u16, Security); 2], kind| async move {
        let (first, second, third, fourth) = join!(
            one(a, tls, kind),
            one(b, tls, kind),
            one(a, start, kind),
            one(b, start, kind)
        );
        first.or(second).or(third).or(fourth)
    };
    let (imap, smtp) = join!(
        first(
            ["imap", "mail"],
            [(993, Security::Tls), (143, Security::StartTls)],
            Kind::Imap
        ),
        first(
            ["smtp", "mail"],
            [(465, Security::Tls), (587, Security::StartTls)],
            Kind::Smtp
        ),
    );
    Some(Servers {
        imap: imap?,
        smtp: smtp?,
        sign_in: SignIn::Password,
    })
}

struct Network;

impl Lookup for Network {
    async fn page(&self, address: Url) -> Option<String> {
        web::text(&address, MOST_BYTES, LONGEST).await
    }

    async fn places(&self, service: String) -> Vec<Place> {
        let read = |record| match record {
            RData::SRV(service) => Some(Place {
                order: service.priority,
                host: service.target.to_ascii(),
                port: service.port,
            }),
            _ => None,
        };
        ask(service, RecordType::SRV)
            .await
            .into_iter()
            .filter_map(read)
            .collect()
    }

    async fn mail_hosts(&self, domain: String) -> Vec<String> {
        let read = |record| match record {
            RData::MX(mail) => Some((mail.preference, mail.exchange.to_ascii())),
            _ => None,
        };
        let mut hosts: Vec<_> = ask(domain, RecordType::MX).await.into_iter().filter_map(read).collect();
        hosts.sort();
        hosts.into_iter().map(|(_, host)| host).collect()
    }

    async fn answers(&self, server: Server, kind: Kind) -> bool {
        matches!(timeout(LONGEST, connect(&server, kind)).await, Ok(Ok(_)))
    }
}

/// Asks the DNS server that this computer uses.
async fn ask(name: String, kind: RecordType) -> Vec<RData> {
    let work = async {
        let resolver = TokioResolver::builder_tokio().ok()?.build().ok()?;
        let found = resolver.lookup(name, kind).await.ok()?;
        Some(found.answers().iter().map(|record| record.data.clone()).collect())
    };
    timeout(LONGEST, work).await.ok().flatten().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::HashMap, sync::Mutex};

    /// A made-up network. It knows only what a test puts in, and remembers every question.
    #[derive(Default)]
    struct Made {
        pages: HashMap<String, String>,
        places: HashMap<String, Vec<Place>>,
        mail_hosts: HashMap<String, Vec<String>>,
        servers: Vec<(String, u16)>,
        asked: Mutex<Vec<String>>,
    }

    impl Lookup for Made {
        async fn page(&self, address: Url) -> Option<String> {
            self.asked.lock().unwrap().push(address.to_string());
            self.pages.get(address.as_str()).cloned()
        }

        async fn places(&self, service: String) -> Vec<Place> {
            self.asked.lock().unwrap().push(service.clone());
            self.places.get(&service).cloned().unwrap_or_default()
        }

        async fn mail_hosts(&self, domain: String) -> Vec<String> {
            self.asked.lock().unwrap().push(domain.clone());
            self.mail_hosts.get(&domain).cloned().unwrap_or_default()
        }

        async fn answers(&self, server: Server, _kind: Kind) -> bool {
            self.asked
                .lock()
                .unwrap()
                .push(format!("{}:{}", server.host, server.port));
            self.servers.contains(&(server.host, server.port))
        }
    }

    fn page(host: &str) -> String {
        let server = |side: &str, kind: &str, port: u16| {
            format!("<{side} type=\"{kind}\"><hostname>{kind}.{host}</hostname><port>{port}</port><socketType>SSL</socketType><username>%EMAILADDRESS%</username></{side}>")
        };
        format!(
            "<clientConfig>{}{}</clientConfig>",
            server("incomingServer", "imap", 993),
            server("outgoingServer", "smtp", 465)
        )
    }

    /// A made-up person at a real provider, or at a number.
    fn at(domain: &str) -> String {
        format!("ana@{domain}")
    }

    /// The one result: the host for reading, where it comes from, and whether the person has to confirm it.
    async fn search(address: &str, made: &Made) -> Option<(String, Source, bool)> {
        let mut found = find(address, made).await;
        assert!(found.len() <= 1);
        found
            .pop()
            .map(|found| (found.servers.imap.host, found.source, found.confirm))
    }

    const OWN: &str = "https://autoconfig.example.org/mail/config-v1.1.xml";
    const WELL_KNOWN: &str = "https://example.org/.well-known/autoconfig/mail/config-v1.1.xml";
    const OPEN: &str = "http://autoconfig.example.org/mail/config-v1.1.xml";
    const DATABASE: &str = "https://autoconfig.thunderbird.net/v1.1/example.org";

    #[tokio::test]
    async fn each_place_is_asked_in_order() {
        let place = |order, host: &str, port| Place {
            order,
            host: host.into(),
            port,
        };
        let mut made = Made::default();
        assert_eq!(search("ana@example.org", &made).await, None);
        made.servers = vec![("mail.example.org".into(), 993), ("smtp.example.org".into(), 587)];
        assert_eq!(
            search("ana@example.org", &made).await,
            Some(("mail.example.org".into(), Source::Guessed, false))
        );
        made.mail_hosts.insert(
            "example.org.".into(),
            vec!["mx1.in.provider.example.".into(), "mx2.other.example.".into()],
        );
        made.pages.insert(
            "https://autoconfig.thunderbird.net/v1.1/provider.example".into(),
            page("provider.example"),
        );
        assert_eq!(
            search("ana@example.org", &made).await,
            Some(("imap.provider.example".into(), Source::Dns, true))
        );
        made.places.insert(
            "_submission._tcp.example.org.".into(),
            vec![place(1, "out.example.org.", 587)],
        );
        made.places.insert(
            "_imaps._tcp.example.org.".into(),
            vec![place(9, "late.example.org.", 993), place(1, "first.example.org.", 993)],
        );
        assert_eq!(
            search("ana@example.org", &made).await,
            Some(("first.example.org".into(), Source::Dns, true))
        );
        for (address, host, source, confirm) in [
            (DATABASE, "database.example", Source::Database, false),
            (OPEN, "open.example", Source::Published, true),
            (WELL_KNOWN, "second.example", Source::Published, false),
            (OWN, "first.example", Source::Published, false),
        ] {
            made.pages.insert(address.into(), page(host));
            assert_eq!(
                search("ana@example.org", &made).await,
                Some((format!("imap.{host}"), source, confirm))
            );
        }
        // A verified page is enough, so nobody else hears about the domain.
        made.asked.lock().unwrap().clear();
        search("ana@example.org", &made).await;
        assert_eq!(made.asked.lock().unwrap()[..], [OWN, WELL_KNOWN]);
    }

    #[tokio::test]
    async fn a_service_that_is_not_there_does_not_count() {
        let mut made = Made::default();
        for (service, host, port) in [
            ("_imaps", ".", 0),
            ("_imap", "imap.example.org.", 143),
            ("_submissions", "smtp.example.org.", 0),
            ("_submission", "192.0.2.1", 587),
        ] {
            made.places.insert(
                format!("{service}._tcp.example.org."),
                vec![Place {
                    order: 0,
                    host: host.into(),
                    port,
                }],
            );
        }
        assert_eq!(search("ana@example.org", &made).await, None);
        made.places.insert(
            "_submission._tcp.example.org.".into(),
            vec![Place {
                order: 0,
                host: "smtp.example.org.".into(),
                port: 587,
            }],
        );
        let found = find("ana@example.org", &made).await.remove(0).servers;
        assert_eq!(
            (found.imap.port, found.imap.security, found.smtp.security),
            (143, Security::StartTls, Security::StartTls)
        );
    }

    #[tokio::test]
    async fn lookups_send_only_the_domain() {
        let made = Made::default();
        search("Ana.Torres+news@Mail.Example.org", &made).await;
        let asked = made.asked.lock().unwrap();
        assert!(
            asked.len() > 10 && asked.iter().any(|one| one.contains("mail.example.org")),
            "{asked:?}"
        );
        for one in asked.iter() {
            let small = one.to_lowercase();
            assert!(
                !["ana", "torres", "news", "@", "%40"]
                    .iter()
                    .any(|part| small.contains(part)),
                "{one}"
            );
        }
    }

    #[tokio::test]
    async fn known_providers_need_no_lookup() {
        let made = Made::default();
        let found = find(&at("GMAIL.com"), &made).await.remove(0);
        assert_eq!(
            (found.servers.sign_in, found.source, found.confirm),
            (SignIn::Google, Source::Known, false)
        );
        assert_eq!(
            find(&at("outlook.com"), &made).await.remove(0).servers.sign_in,
            SignIn::Microsoft
        );
        assert_eq!(made.asked.lock().unwrap()[..], [""; 0]);
    }

    #[tokio::test]
    async fn the_provider_of_a_domain_is_known_by_its_mail_host() {
        for (host, imap, sign_in) in [
            ("ASPMX.L.google.com.", Some("imap.gmail.com"), SignIn::Google),
            (
                "example-org.mail.protection.outlook.com.",
                Some("outlook.office365.com"),
                SignIn::Microsoft,
            ),
            ("notgoogle.com.", None, SignIn::Password),
            ("google.com.bad.example.", None, SignIn::Password),
            ("localhost.", None, SignIn::Password),
        ] {
            let made = Made {
                mail_hosts: HashMap::from([("example.org.".to_string(), vec![host.to_string()])]),
                ..Made::default()
            };
            let found = find("ana@example.org", &made).await.pop();
            assert_eq!(
                found.as_ref().map(|found| found.servers.imap.host.as_str()),
                imap,
                "{host}"
            );
            assert!(
                found.is_none_or(|found| found.confirm && found.servers.sign_in == sign_in),
                "{host}"
            );
        }
    }

    #[test]
    fn a_domain_is_read_as_computers_write_it() {
        for (address, expected) in [
            (" ana@example.org ", Some("example.org")),
            ("ana@EXAMPLE.org.", Some("example.org")),
            ("\"a@b\"@example.org", Some("example.org")),
            ("ana@b\u{fc}cher.example", Some("xn--bcher-kva.example")),
            ("ana", None),
            ("@example.org", None),
            ("ana@", None),
            ("ana@localhost", None),
            ("ana@[192.0.2.1]", None),
            ("ana@example.org/path", None),
            ("ana@example.org:99", None),
            ("ana@.example.org", None),
        ] {
            assert_eq!(domain(address).as_deref(), expected, "{address}");
        }
        assert_eq!(domain(&at("192.0.2.1")), None);
    }

    #[tokio::test]
    async fn an_end_that_many_owners_share_is_never_asked() {
        let mut made = Made::default();
        made.mail_hosts
            .insert("example.co.uk.".into(), vec!["mail.example.co.uk.".into()]);
        made.pages.insert(
            "https://autoconfig.co.uk/mail/config-v1.1.xml".into(),
            page("bad.example"),
        );
        made.servers = vec![("imap.example.co.uk".into(), 993), ("smtp.example.co.uk".into(), 465)];
        assert_eq!(
            search(&at("example.co.uk"), &made).await,
            Some(("imap.example.co.uk".into(), Source::Guessed, false))
        );
        assert!(!made
            .asked
            .lock()
            .unwrap()
            .iter()
            .any(|one| one.contains("/co.uk") || one.contains("autoconfig.co.uk")));
    }

    #[tokio::test]
    async fn a_hosted_domain_gets_all_servers_of_its_provider() {
        let mut made = Made::default();
        made.mail_hosts
            .insert("example.org.".into(), vec!["mx01.mail.icloud.com.".into()]);
        let servers = find("ana@example.org", &made).await.remove(0).servers;
        assert_eq!((servers.imap.login, servers.smtp.login), (Login::Other, Login::Other));
        assert_eq!(
            find(&at("icloud.com"), &made).await.remove(0).servers.imap.login,
            Login::Address
        );
        for (service, host) in [("_imaps", "imap.gmail.com."), ("_submissions", "smtp.bad.example.")] {
            made.places.insert(
                format!("{service}._tcp.example.org."),
                vec![Place {
                    order: 0,
                    host: host.into(),
                    port: 465,
                }],
            );
        }
        let servers = find("ana@example.org", &made).await.remove(0).servers;
        assert_eq!(
            (servers.sign_in, servers.smtp.host.as_str()),
            (SignIn::Google, "smtp.gmail.com")
        );
    }
}
