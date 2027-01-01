//! Finds the servers of an address, and checks that they accept a sign-in.
//!
//! Every lookup sends only the domain. The person sees the servers before a password goes to them.

pub(crate) mod check;
mod known;
mod published;

pub use check::{check, CheckError, Side};

use crate::{pictures, web};
use check::{connect, Kind};
use hickory_resolver::{
    proto::rr::{RData, RecordType},
    TokioResolver,
};
use serde::{Deserialize, Serialize};
use std::{future::Future, net::IpAddr, pin::pin, time::Duration};
use tokio::{
    join, select,
    time::{timeout, timeout_at, Instant},
};
use url::{Host, Url};

/// Settings are a few kilobytes.
const MOST_BYTES: usize = 256 << 10;
const LONGEST: Duration = Duration::from_secs(8);
/// For everything together. The last `LONGEST` of it is for the usual names, so they always get their turn.
const LONGEST_SEARCH: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Security {
    Tls,
    /// The connection starts without encryption, and nothing is said before that has changed.
    StartTls,
}

/// The name that the server expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Login {
    /// The whole address.
    Address,
    /// The part before the `@`.
    Name,
    /// Another one, which only the person knows.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub login: Login,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SignIn {
    Password,
    /// A password for one app, which the person makes on the site of the provider.
    AppPassword,
    /// In the browser, or with an app password.
    Google,
    /// In the browser only, which Heron cannot do yet.
    Microsoft,
    /// In the browser only, at a provider that Heron does not know. A password does not work there.
    Browser,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Servers {
    pub imap: Server,
    pub smtp: Server,
}

/// One server, and how people sign in there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Half {
    server: Server,
    sign_in: SignIn,
}

/// What one place says. Either server can be missing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Pair {
    imap: Option<Half>,
    smtp: Option<Half>,
}

impl Pair {
    fn reading(server: Option<Server>) -> Pair {
        Pair {
            imap: server.map(Half::password),
            smtp: None,
        }
    }

    fn sending(server: Option<Server>) -> Pair {
        Pair {
            imap: None,
            smtp: server.map(Half::password),
        }
    }

    fn complete(&self) -> bool {
        self.imap.is_some() && self.smtp.is_some()
    }

    /// How people sign in to both. One server without passwords is enough to say so.
    fn sign_in(&self) -> SignIn {
        let halves = || [&self.imap, &self.smtp].into_iter().flatten();
        halves()
            .find(|half| half.sign_in == SignIn::Browser)
            .or(halves().next())
            .map_or(SignIn::Password, |half| half.sign_in)
    }
}

impl Half {
    fn password(server: Server) -> Half {
        Half {
            server,
            sign_in: SignIn::Password,
        }
    }
}

/// Where the settings come from, in the order in which Heron looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Known,
    Published,
    Database,
    Dns,
    Guessed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    /// Missing if only the other one was found. Then the person has to type it.
    pub imap: Option<Server>,
    pub smtp: Option<Server>,
    pub sign_in: SignIn,
    /// The first place that had something that counts. A later one can have added the other server.
    pub source: Source,
    /// Someone in between could have changed at least one of the servers, so the person has to confirm the servers.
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

/// The servers from the first places that have them. Empty when the person has to type the servers.
pub async fn find_servers(address: &str) -> Vec<Found> {
    find(address, &Network::new()).await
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
    let mut search = Search {
        lookup,
        until: Instant::now() + LONGEST_SEARCH - LONGEST,
        person: &domain,
        pair: Pair::default(),
        source: None,
        confirm: false,
    };
    if let Some(pair) = known::by_domain(&domain) {
        (search.pair, search.source) = (pair, Some(Source::Known));
        return search.found();
    }
    if !search.listed().await && !shared(&domain) {
        search.guessed().await;
    }
    search.found()
}

/// Whether many owners share this end, such as `co.uk`. Anyone can register `autoconfig.co.uk` and `imap.co.uk`.
fn shared(domain: &str) -> bool {
    psl::domain_str(domain).is_none()
}

/// What was found up to now.
struct Search<'a, L> {
    lookup: &'a L,
    /// The end of the time for everything that someone wrote down.
    until: Instant,
    /// The domain of the address, which some files leave to be filled in.
    person: &'a str,
    pair: Pair,
    source: Option<Source>,
    confirm: bool,
}

impl<L: Lookup> Search<'_, L> {
    /// Fills in what is missing. Both servers of one place are better than a half that the person has to confirm, and take its place.
    /// Like the steps below, it says whether both servers are there now.
    fn add(&mut self, more: Pair, source: Source, confirm: bool) -> bool {
        if self.replaceable() && more.complete() {
            (self.pair, self.source, self.confirm) = Default::default();
        }
        let Pair { imap, smtp } = &self.pair;
        if (imap.is_none() && more.imap.is_some()) || (smtp.is_none() && more.smtp.is_some()) {
            let Pair { imap, smtp } = std::mem::take(&mut self.pair);
            self.pair = known::whole(Pair {
                imap: imap.or(more.imap),
                smtp: smtp.or(more.smtp),
            });
            self.source.get_or_insert(source);
            self.confirm |= confirm;
        }
        self.pair.complete()
    }

    /// Whether there is only a half that the person has to confirm.
    fn replaceable(&self) -> bool {
        self.confirm && !self.pair.complete()
    }

    /// Looks for both servers at once, and does not wait for one that is there already, unless both together could take its place.
    async fn add_both(
        &mut self,
        imap: impl Future<Output = Option<Server>>,
        smtp: impl Future<Output = Option<Server>>,
        source: Source,
        confirm: bool,
    ) -> bool {
        if self.replaceable() {
            let (imap, smtp) = join!(imap, smtp);
            // These places do not say how people sign in, so what the half says still counts.
            let sign_in = self.pair.sign_in();
            let half = |server| Half { server, sign_in };
            let pair = Pair {
                imap: imap.map(half),
                smtp: smtp.map(half),
            };
            return self.add(pair, source, confirm);
        }
        let (mut imap, mut smtp) = (pin!(imap), pin!(smtp));
        select! {
            biased;
            found = &mut imap => {
                self.add(Pair::reading(found), source, confirm) || self.add(Pair::sending(smtp.await), source, confirm)
            }
            found = &mut smtp => {
                self.add(Pair::sending(found), source, confirm) || self.add(Pair::reading(imap.await), source, confirm)
            }
        }
    }

    fn found(self) -> Vec<Found> {
        let Some(source) = self.source else {
            return vec![];
        };
        vec![Found {
            sign_in: self.pair.sign_in(),
            source,
            confirm: self.confirm,
            imap: self.pair.imap.map(|half| half.server),
            smtp: self.pair.smtp.map(|half| half.server),
        }]
    }

    /// Everything that someone wrote down.
    async fn listed(&mut self) -> bool {
        let domain = self.person;
        (!shared(domain) && self.published(domain, Source::Published, false).await)
            || self.database(domain, Source::Database, false).await
            // Answers from DNS are not signed.
            || self.services(domain).await
            || self.mail_provider(domain).await
    }

    /// What the domain itself publishes. Without a verified connection, the person has to confirm it.
    async fn published(&mut self, domain: &str, source: Source, confirm: bool) -> bool {
        let own = format!("autoconfig.{domain}/mail/config-v1.1.xml");
        let well_known = format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml");
        let safe = together(self.settings(format!("https://{own}")), self.settings(well_known)).await;
        if self.add(safe.clone(), source, confirm) {
            return true;
        }
        let open = self.settings(format!("http://{own}")).await;
        // This only adds to what the same domain says over a verified connection.
        let pair = Pair {
            imap: safe.imap.or(open.imap),
            smtp: safe.smtp.or(open.smtp),
        };
        self.add(pair, source, true)
    }

    async fn settings(&self, address: String) -> Pair {
        let read = async {
            let page = within(self.until, self.lookup.page(Url::parse(&address).ok()?)).await?;
            published::read(&page, self.person)
        };
        read.await.unwrap_or_default()
    }

    async fn database(&mut self, domain: &str, source: Source, confirm: bool) -> bool {
        let address = format!("https://autoconfig.thunderbird.net/v1.1/{domain}");
        let pair = self.settings(address).await;
        self.add(pair, source, confirm)
    }

    async fn services(&mut self, domain: &str) -> bool {
        let (lookup, until) = (self.lookup, self.until);
        let first = |name: &'static str, security| async move {
            let mut places = within(until, lookup.places(format!("{name}._tcp.{domain}."))).await;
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
        let imap = better(first("_imaps", Security::Tls), first("_imap", Security::StartTls));
        let smtp = better(
            first("_submissions", Security::Tls),
            first("_submission", Security::StartTls),
        );
        self.add_both(imap, smtp, Source::Dns, true).await
    }

    /// The settings of the company that receives the mail of a domain.
    async fn mail_provider(&mut self, domain: &str) -> bool {
        // What the MX host leads to must not take the place of a server that was published over a verified connection.
        if self.source.is_some() && !self.confirm {
            return false;
        }
        let hosts = within(self.until, self.lookup.mail_hosts(format!("{domain}."))).await;
        let Some(host) = hosts.first().and_then(|host| host_name(host)) else {
            return false;
        };
        if let Some(pair) = known::by_mail_host(&host) {
            return self.add(pair, Source::Dns, true);
        }
        // `example.net` for `mx1.mail.example.net`, and `mail.example.net` for names such as `example.co.uk`.
        let parts: Vec<&str> = host.split('.').collect();
        let mut tried = vec![domain.to_string()];
        for start in [1, parts.len().saturating_sub(3), parts.len().saturating_sub(2)] {
            let provider = parts.get(start..).unwrap_or_default().join(".");
            if shared(&provider) || tried.contains(&provider) {
                continue;
            }
            if let Some(pair) = known::by_domain(&provider) {
                return self.add(pair, Source::Dns, true);
            }
            if self.published(&provider, Source::Dns, true).await || self.database(&provider, Source::Dns, true).await {
                return true;
            }
            tried.push(provider);
        }
        false
    }

    /// The usual names for what is still missing or could be replaced, if a server with a valid certificate for that name is there.
    async fn guessed(&mut self) -> bool {
        let (lookup, domain) = (self.lookup, self.person);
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
        let first = |missing: bool, [a, b]: [&'static str; 2], [tls, start]: [(u16, Security); 2], kind| async move {
            if !missing {
                return None;
            }
            better(
                either(one(a, tls, kind), one(b, tls, kind)),
                either(one(a, start, kind), one(b, start, kind)),
            )
            .await
        };
        let imap = first(
            self.pair.imap.is_none() || self.replaceable(),
            ["imap", "mail"],
            [(993, Security::Tls), (143, Security::StartTls)],
            Kind::Imap,
        );
        let smtp = first(
            self.pair.smtp.is_none() || self.replaceable(),
            ["smtp", "mail"],
            [(465, Security::Tls), (587, Security::StartTls)],
            Kind::Smtp,
        );
        self.add_both(imap, smtp, Source::Guessed, false).await
    }
}

/// What comes in time, or nothing. When the time is over, the work does not even start.
async fn within<T: Default>(until: Instant, work: impl Future<Output = T>) -> T {
    if Instant::now() >= until {
        return T::default();
    }
    timeout_at(until, work).await.unwrap_or_default()
}

/// What two equally good places say. Both servers of one place are better than one of each, and then `one` counts more.
async fn together(one: impl Future<Output = Pair>, other: impl Future<Output = Pair>) -> Pair {
    let (mut one, mut other) = (pin!(one), pin!(other));
    let (one, other) = select! {
        biased;
        pair = &mut one => match pair.complete() {
            true => return pair,
            false => (pair, other.await),
        },
        pair = &mut other => match pair.complete() {
            true => return pair,
            false => (one.await, pair),
        },
    };
    if other.complete() && !one.complete() {
        return other;
    }
    Pair {
        imap: one.imap.or(other.imap),
        smtp: one.smtp.or(other.smtp),
    }
}

/// The one that has something first.
async fn either<T>(one: impl Future<Output = Option<T>>, other: impl Future<Output = Option<T>>) -> Option<T> {
    select! {
        biased;
        Some(found) = one => Some(found),
        Some(found) = other => Some(found),
        else => None,
    }
}

/// `best`, or `other` if there is none. Both run at once, and nobody waits for `other` when `best` has something.
async fn better<T>(best: impl Future<Output = Option<T>>, other: impl Future<Output = Option<T>>) -> Option<T> {
    let (mut best, mut other) = (pin!(best), pin!(other));
    select! {
        biased;
        found = &mut best => match found {
            Some(found) => Some(found),
            None => other.await,
        },
        found = &mut other => best.await.or(found),
    }
}

struct Network {
    public: fn(IpAddr) -> bool,
    /// Asks the DNS server that this computer uses.
    resolver: Option<TokioResolver>,
}

impl Network {
    fn new() -> Network {
        Network {
            public: pictures::public,
            resolver: TokioResolver::builder_tokio()
                .ok()
                .and_then(|builder| builder.build().ok()),
        }
    }

    async fn ask(&self, name: String, kind: RecordType) -> Vec<RData> {
        let work = async {
            let found = self.resolver.as_ref()?.lookup(name, kind).await.ok()?;
            Some(found.answers().iter().map(|record| record.data.clone()).collect())
        };
        timeout(LONGEST, work).await.ok().flatten().unwrap_or_default()
    }
}

impl Lookup for Network {
    async fn page(&self, address: Url) -> Option<String> {
        web::text(&address, MOST_BYTES, LONGEST, self.public).await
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
        self.ask(service, RecordType::SRV)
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
        let mut hosts: Vec<_> = self
            .ask(domain, RecordType::MX)
            .await
            .into_iter()
            .filter_map(read)
            .collect();
        hosts.sort();
        hosts.into_iter().map(|(_, host)| host).collect()
    }

    async fn answers(&self, server: Server, kind: Kind) -> bool {
        matches!(timeout(LONGEST, connect(&server, kind)).await, Ok(Ok(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hickory_resolver::{
        config::{NameServerConfig, ResolverConfig},
        net::runtime::TokioRuntimeProvider,
    };
    use std::{collections::HashMap, sync::Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A made-up network. It knows only what a test puts in, and remembers every question.
    #[derive(Default)]
    struct Made {
        pages: HashMap<String, String>,
        places: HashMap<String, Vec<Place>>,
        mail_hosts: HashMap<String, Vec<String>>,
        servers: Vec<(String, u16)>,
        /// Parts of the questions that never get an answer. The real network gives up after `LONGEST`.
        slow: &'static [&'static str],
        asked: Mutex<Vec<String>>,
    }

    impl Made {
        async fn ask(&self, question: String) {
            let slow = self.slow.iter().any(|part| question.contains(part));
            self.asked.lock().unwrap().push(question);
            if slow {
                tokio::time::sleep(LONGEST).await;
            }
        }
    }

    impl Lookup for Made {
        async fn page(&self, address: Url) -> Option<String> {
            self.ask(address.to_string()).await;
            self.pages.get(address.as_str()).cloned()
        }

        async fn places(&self, service: String) -> Vec<Place> {
            self.ask(service.clone()).await;
            self.places.get(&service).cloned().unwrap_or_default()
        }

        async fn mail_hosts(&self, domain: String) -> Vec<String> {
            self.ask(domain.clone()).await;
            self.mail_hosts.get(&domain).cloned().unwrap_or_default()
        }

        async fn answers(&self, server: Server, _kind: Kind) -> bool {
            self.ask(format!("{}:{}", server.host, server.port)).await;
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
            .map(|found| (found.imap.unwrap().host, found.source, found.confirm))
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
        assert_eq!(made.asked.lock().unwrap()[..], [OWN]);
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
        let found = find("ana@example.org", &made).await.remove(0);
        assert_eq!((found.imap.unwrap().port, found.smtp), (143, None));
        made.places.insert(
            "_submission._tcp.example.org.".into(),
            vec![Place {
                order: 0,
                host: "smtp.example.org.".into(),
                port: 587,
            }],
        );
        let found = find("ana@example.org", &made).await.remove(0);
        let (imap, smtp) = (found.imap.unwrap(), found.smtp.unwrap());
        assert_eq!(
            (imap.port, imap.security, smtp.security),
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
            (found.sign_in, found.source, found.confirm),
            (SignIn::Google, Source::Known, false)
        );
        assert_eq!(
            find(&at("outlook.com"), &made).await.remove(0).sign_in,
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
                found.as_ref().map(|found| found.imap.as_ref().unwrap().host.as_str()),
                imap,
                "{host}"
            );
            assert!(
                found.is_none_or(|found| found.confirm && found.sign_in == sign_in),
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
        // Also when the address is directly there.
        for name in ["imap.co.uk", "smtp.co.uk", "mail.co.uk"] {
            made.servers.extend([(name.into(), 993), (name.into(), 465)]);
        }
        assert_eq!(find(&at("co.uk"), &made).await, []);
        assert!(!made
            .asked
            .lock()
            .unwrap()
            .iter()
            .any(|one| one.contains("autoconfig.co.uk") || one.contains("mail.co.uk:")));
    }

    #[tokio::test]
    async fn a_hosted_domain_gets_all_servers_of_its_provider() {
        let mut made = Made::default();
        made.mail_hosts
            .insert("example.org.".into(), vec!["mx01.mail.icloud.com.".into()]);
        let found = find("ana@example.org", &made).await.remove(0);
        assert_eq!(
            (found.imap.unwrap().login, found.smtp.unwrap().login),
            (Login::Other, Login::Other)
        );
        assert_eq!(
            find(&at("icloud.com"), &made).await.remove(0).imap.unwrap().login,
            Login::Address
        );
        for (imap, smtp) in [
            ("imap.gmail.com.", "smtp.bad.example."),
            ("imap.bad.example.", "smtp.googlemail.com."),
        ] {
            for (service, host) in [("_imaps", imap), ("_submissions", smtp)] {
                made.places.insert(
                    format!("{service}._tcp.example.org."),
                    vec![Place {
                        order: 0,
                        host: host.into(),
                        port: 465,
                    }],
                );
            }
            let found = find("ana@example.org", &made).await.remove(0);
            assert_eq!(
                (found.sign_in, both(&found)),
                (SignIn::Google, ["imap.gmail.com", "smtp.gmail.com"])
            );
        }
    }

    fn both(found: &Found) -> [&str; 2] {
        [&found.imap, &found.smtp].map(|server| server.as_ref().map_or("", |server| server.host.as_str()))
    }

    /// A page that lists only one server.
    fn half(side: &str, kind: &str, host: &str, way: &str) -> String {
        format!("<clientConfig><{side} type=\"{kind}\"><hostname>{host}</hostname><port>993</port><socketType>SSL</socketType><authentication>{way}</authentication></{side}></clientConfig>")
    }

    #[tokio::test]
    async fn halves_from_different_places_are_joined() {
        let imap = |host: &str| half("incomingServer", "imap", host, "password-cleartext");
        let smtp = |host: &str| half("outgoingServer", "smtp", host, "password-cleartext");
        let (a, b) = ("a.example.net", "b.example.net");
        let google = ["imap.gmail.com", "smtp.gmail.com"];
        for (pages, servers, expected, source, confirm) in [
            (vec![(OWN, imap(a))], vec![], [a, ""], Source::Published, false),
            (vec![(DATABASE, smtp(b))], vec![], ["", b], Source::Database, false),
            (
                vec![(OWN, imap(a)), (WELL_KNOWN, smtp(b))],
                vec![],
                [a, b],
                Source::Published,
                false,
            ),
            // The first place wins, and a later one adds only what is missing.
            (
                vec![(OWN, imap(a)), (DATABASE, page("example.com"))],
                vec![],
                [a, "smtp.example.com"],
                Source::Published,
                false,
            ),
            // Only one of the two came without a verified connection.
            (
                vec![(WELL_KNOWN, imap(a)), (OPEN, smtp(b))],
                vec![],
                [a, b],
                Source::Published,
                true,
            ),
            (
                vec![(OPEN, smtp(b)), (DATABASE, imap(a))],
                vec![],
                [a, b],
                Source::Published,
                true,
            ),
            (
                vec![(OWN, imap(a))],
                vec![("imap.example.org", 993), ("mail.example.org", 465)],
                [a, "mail.example.org"],
                Source::Published,
                false,
            ),
            (
                vec![],
                vec![("smtp.example.org", 587)],
                ["", "smtp.example.org"],
                Source::Guessed,
                false,
            ),
            // Never one server of a known provider and one of someone else.
            (
                vec![(OWN, imap(a)), (DATABASE, smtp("smtp.gmail.com"))],
                vec![],
                google,
                Source::Published,
                false,
            ),
            (
                vec![(OWN, smtp(b)), (OPEN, imap("imap.googlemail.com"))],
                vec![],
                google,
                Source::Published,
                true,
            ),
        ] {
            let made = Made {
                pages: pages.iter().map(|(at, page)| (at.to_string(), page.clone())).collect(),
                servers: servers.iter().map(|(host, port)| (host.to_string(), *port)).collect(),
                ..Made::default()
            };
            let found = find("ana@example.org", &made).await.remove(0);
            assert_eq!(
                (both(&found), found.source, found.confirm),
                (expected, source, confirm),
                "{pages:?} {servers:?}"
            );
            assert_eq!(found.sign_in == SignIn::Google, expected == google);
        }
    }

    #[tokio::test]
    async fn a_whole_pair_is_better_than_a_half_to_confirm() {
        let imap = |host: &str| half("incomingServer", "imap", host, "password-cleartext");
        let smtp = |host: &str| half("outgoingServer", "smtp", host, "password-cleartext");
        let (a, b) = ("a.example.net", "b.example.net");
        let whole = ["imap.example.com", "smtp.example.com"];
        let own = ["imap.example.org", "smtp.example.org"];
        let guesses = || own.into_iter().zip([993, 465]).collect();
        let provider = "https://autoconfig.thunderbird.net/v1.1/provider.example";
        for (pages, listed, servers, expected, source, confirm) in [
            // Nothing is left of the half, so its place no longer counts.
            (
                vec![(OPEN, imap(a)), (DATABASE, page("example.com"))],
                services([]),
                vec![],
                whole,
                Source::Database,
                false,
            ),
            (
                vec![(OPEN, smtp(b)), (provider, page("example.com"))],
                services([]),
                vec![],
                whole,
                Source::Dns,
                true,
            ),
            (
                vec![(provider, page("example.com"))],
                services(["_imaps"]),
                vec![],
                whole,
                Source::Dns,
                true,
            ),
            // The two answers of DNS are one pair, whichever comes first.
            (
                vec![(OPEN, smtp(b))],
                services(["_imaps", "_submissions"]),
                vec![],
                [a, a],
                Source::Dns,
                true,
            ),
            (
                vec![(OPEN, imap(b))],
                services(["_imaps", "_submissions"]),
                vec![],
                [a, a],
                Source::Dns,
                true,
            ),
            (
                vec![(OPEN, imap(a))],
                services([]),
                guesses(),
                own,
                Source::Guessed,
                false,
            ),
            (
                vec![],
                services(["_submissions"]),
                guesses(),
                own,
                Source::Guessed,
                false,
            ),
            // Without a whole pair, halves are joined.
            (
                vec![(OPEN, smtp(b))],
                services(["_imaps"]),
                vec![],
                [a, b],
                Source::Published,
                true,
            ),
            (
                vec![(OPEN, imap(a))],
                services([]),
                vec![("smtp.example.org", 465)],
                [a, "smtp.example.org"],
                Source::Published,
                true,
            ),
            (
                vec![(OPEN, imap(a))],
                services([]),
                vec![("imap.example.org", 993)],
                [a, ""],
                Source::Published,
                true,
            ),
        ] {
            let made = Made {
                pages: pages.iter().map(|(at, page)| (at.to_string(), page.clone())).collect(),
                places: listed.clone(),
                mail_hosts: HashMap::from([("example.org.".to_string(), vec!["mx1.provider.example.".to_string()])]),
                servers: servers.iter().map(|(host, port)| (host.to_string(), *port)).collect(),
                ..Made::default()
            };
            let found = find("ana@example.org", &made).await.remove(0);
            assert_eq!(
                (both(&found), found.source, found.confirm),
                (expected, source, confirm),
                "{pages:?} {listed:?} {servers:?}"
            );
        }
    }

    #[tokio::test]
    async fn the_mail_host_does_not_replace_a_published_server() {
        let imap = half("incomingServer", "imap", "a.example.net", "password-cleartext");
        for mx in ["aspmx.l.google.com.", "mx1.gmail.com.", "mx1.provider.example."] {
            let made = Made {
                pages: HashMap::from([
                    (OWN.to_string(), imap.clone()),
                    (
                        "https://autoconfig.thunderbird.net/v1.1/provider.example".to_string(),
                        page("gmail.com"),
                    ),
                ]),
                mail_hosts: HashMap::from([("example.org.".to_string(), vec![mx.to_string()])]),
                ..Made::default()
            };
            let found = find("ana@example.org", &made).await.remove(0);
            assert_eq!(
                (both(&found), found.source, found.confirm),
                (["a.example.net", ""], Source::Published, false),
                "{mx}"
            );
        }
    }

    #[tokio::test]
    async fn the_own_page_of_a_mail_provider_has_to_be_confirmed() {
        for address in [
            "https://autoconfig.provider.example/mail/config-v1.1.xml",
            "https://provider.example/.well-known/autoconfig/mail/config-v1.1.xml",
        ] {
            let made = Made {
                pages: HashMap::from([(address.to_string(), page("provider.example"))]),
                mail_hosts: HashMap::from([("example.org.".to_string(), vec!["mx1.provider.example.".to_string()])]),
                ..Made::default()
            };
            assert_eq!(
                search("ana@example.org", &made).await,
                Some(("imap.provider.example".into(), Source::Dns, true)),
                "{address}"
            );
        }
    }

    #[tokio::test]
    async fn an_open_page_of_a_provider_only_adds_to_its_verified_one() {
        let open = "http://autoconfig.provider.example/mail/config-v1.1.xml";
        for (address, side, kind, expected) in [
            (
                "https://autoconfig.provider.example/mail/config-v1.1.xml",
                "incomingServer",
                "imap",
                ["a.example.net", "smtp.example.com"],
            ),
            (
                "https://provider.example/.well-known/autoconfig/mail/config-v1.1.xml",
                "outgoingServer",
                "smtp",
                ["imap.example.com", "a.example.net"],
            ),
        ] {
            let made = Made {
                pages: HashMap::from([
                    (
                        address.to_string(),
                        half(side, kind, "a.example.net", "password-cleartext"),
                    ),
                    (open.to_string(), page("example.com")),
                ]),
                mail_hosts: HashMap::from([("example.org.".to_string(), vec!["mx1.provider.example.".to_string()])]),
                ..Made::default()
            };
            let found = find("ana@example.org", &made).await.remove(0);
            assert_eq!(
                (both(&found), found.source, found.confirm),
                (expected, Source::Dns, true),
                "{address}"
            );
        }
    }

    #[tokio::test]
    async fn a_place_that_does_not_say_how_to_sign_in_changes_nothing_about_it() {
        let own =
            || [("imap.example.org", 993), ("smtp.example.org", 465)].map(|(host, port)| (host.to_string(), port));
        for (database, listed, servers, expected) in [
            (None, services([]), own().to_vec(), SignIn::Browser),
            (None, services(["_imaps", "_submissions"]), vec![], SignIn::Browser),
            // This one says it.
            (Some(page("example.com")), services([]), vec![], SignIn::Password),
        ] {
            let mut made = Made {
                pages: HashMap::from([(
                    OPEN.to_string(),
                    half("incomingServer", "imap", "a.example.net", "OAuth2"),
                )]),
                places: listed,
                servers,
                ..Made::default()
            };
            made.pages.extend(database.map(|page| (DATABASE.to_string(), page)));
            let found = find("ana@example.org", &made).await.remove(0);
            assert!(found.imap.is_some() && found.smtp.is_some());
            assert_eq!(found.sign_in, expected, "{:?}", found.source);
        }
    }

    #[tokio::test]
    async fn one_server_without_passwords_is_enough_to_say_so() {
        let mut made = Made::default();
        for (address, side, kind, way) in [
            (OWN, "incomingServer", "imap", "password-cleartext"),
            (DATABASE, "outgoingServer", "smtp", "OAuth2"),
        ] {
            made.pages
                .insert(address.into(), half(side, kind, "a.example.net", way));
        }
        let found = find("ana@example.org", &made).await.remove(0);
        assert_eq!(found.sign_in, SignIn::Browser);
    }

    fn services<const N: usize>(names: [&str; N]) -> HashMap<String, Vec<Place>> {
        let place = Place {
            order: 0,
            host: "a.example.net.".into(),
            port: 993,
        };
        names
            .map(|name| (format!("{name}._tcp.example.org."), vec![place.clone()]))
            .into()
    }

    /// How long a search takes on a network where some questions never get an answer, and what it finds.
    async fn slow_search(slow: &'static [&'static str], made: Made) -> (Duration, Vec<Found>) {
        let start = tokio::time::Instant::now();
        let found = find("ana@example.org", &Made { slow, ..made }).await;
        (start.elapsed(), found)
    }

    #[tokio::test(start_paused = true)]
    async fn a_search_ends_and_keeps_what_it_found() {
        let most = Duration::from_secs(30);
        let (time, found) = slow_search(&[""], Made::default()).await;
        assert!(time <= most && found.is_empty(), "{time:?}");
        // When the time is over, nobody else hears about the domain.
        let made = Made {
            slow: &[""],
            ..Made::default()
        };
        find("ana@example.org", &made).await;
        assert!(!made.asked.lock().unwrap().iter().any(|one| one.contains("_tcp")));
        // The time runs out while a better connection could still come.
        let made = Made {
            places: services(["_imap", "_submission"]),
            ..Made::default()
        };
        let (time, found) = slow_search(&["autoconfig.example.org", "_imaps"], made).await;
        assert_eq!((time.as_secs(), found[0].confirm), (22, true));
        assert_eq!(both(&found[0]), ["a.example.net"; 2]);
        // The time runs out after the first half.
        let imap = half("incomingServer", "imap", "a.example.net", "password-cleartext");
        let made = Made {
            pages: HashMap::from([(OWN.to_string(), imap)]),
            ..Made::default()
        };
        let slow = &["/.well-known", "http://", "thunderbird", "_tcp", ":"];
        let (time, found) = slow_search(slow, made).await;
        assert!(time <= most, "{time:?}");
        assert_eq!(both(&found[0]), ["a.example.net", ""]);
        // Also with a half that a whole pair could replace.
        let imap = half("incomingServer", "imap", "a.example.net", "password-cleartext");
        let made = Made {
            pages: HashMap::from([(OPEN.to_string(), imap)]),
            servers: vec![("smtp.example.org".into(), 465)],
            ..Made::default()
        };
        let slow = &["https://", "_tcp", "imap.", "mail."];
        let (time, found) = slow_search(slow, made).await;
        assert!(time <= most, "{time:?}");
        assert_eq!(both(&found[0]), ["a.example.net", "smtp.example.org"]);
        // The usual names still get their turn.
        let made = Made {
            servers: vec![("mail.example.org".into(), 143), ("smtp.example.org".into(), 465)],
            ..Made::default()
        };
        let slow = &["http", "_tcp", "imap.", "mail.example.org:993", "mail.example.org:465"];
        let (time, found) = slow_search(slow, made).await;
        assert!(time <= most, "{time:?}");
        assert_eq!(both(&found[0]), ["mail.example.org", "smtp.example.org"]);
    }

    #[tokio::test(start_paused = true)]
    async fn nobody_waits_when_nothing_better_can_come() {
        let guess = |imap: &str, smtp: &str| Made {
            servers: vec![(imap.into(), 993), (smtp.into(), 465)],
            ..Made::default()
        };
        let listed = |address: &str| Made {
            pages: HashMap::from([(address.to_string(), page("example.net"))]),
            ..Made::default()
        };
        let services = Made {
            places: services(["_imaps", "_submissions"]),
            ..Made::default()
        };
        for (slow, made) in [
            (
                &["mail.", ":143", ":587"][..],
                guess("imap.example.org", "smtp.example.org"),
            ),
            (
                &["imap.example", "smtp.example", ":143", ":587"],
                guess("mail.example.org", "mail.example.org"),
            ),
            (&["/.well-known"], listed(OWN)),
            (&["autoconfig.example.org"], listed(WELL_KNOWN)),
            (&["_imap._", "_submission._"], services),
        ] {
            let (time, found) = slow_search(slow, made).await;
            assert!(time.is_zero(), "{slow:?} {time:?}");
            assert!(found[0].imap.is_some() && found[0].smtp.is_some());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_better_connection_wins_also_when_it_comes_later() {
        let mail = |port| ("mail.example.org".to_string(), port);
        let guessed = Made {
            servers: vec![mail(993), mail(143), mail(465), mail(587)],
            ..Made::default()
        };
        let listed = Made {
            places: services(["_imaps", "_imap", "_submissions", "_submission"]),
            ..Made::default()
        };
        for (slow, made) in [(&[":993", ":465"][..], guessed), (&["_imaps", "_submissions"], listed)] {
            let (_, mut found) = slow_search(slow, made).await;
            let found = found.remove(0);
            assert_eq!(
                [found.imap, found.smtp].map(|server| server.unwrap().security),
                [Security::Tls; 2],
                "{slow:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_faster_of_two_equal_places_does_not_decide() {
        let imap = |host: &str| half("incomingServer", "imap", host, "password-cleartext");
        let whole = ["imap.example.com", "smtp.example.com"];
        for (own, well_known, expected) in [
            (imap("a.example.net"), page("example.com"), whole),
            (page("example.com"), imap("a.example.net"), whole),
            (imap("a.example.net"), imap("b.example.net"), ["a.example.net", ""]),
        ] {
            for slow in [&[OWN][..], &[WELL_KNOWN], &[]] {
                let made = Made {
                    pages: HashMap::from([
                        (OWN.to_string(), own.clone()),
                        (WELL_KNOWN.to_string(), well_known.clone()),
                    ]),
                    ..Made::default()
                };
                let (_, found) = slow_search(slow, made).await;
                assert_eq!(both(&found[0]), expected, "{slow:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_server_that_was_found_is_not_guessed_again() {
        for (side, kind, other) in [("incomingServer", "imap", "smtp"), ("outgoingServer", "smtp", "imap")] {
            let page = half(side, kind, "a.example.net", "password-cleartext");
            let made = Made {
                pages: HashMap::from([(OWN.to_string(), page)]),
                ..Made::default()
            };
            find("ana@example.org", &made).await;
            let asked = made.asked.lock().unwrap();
            let guessed = |name: &str| asked.iter().any(|one| one.starts_with(&format!("{name}.example.org:")));
            assert!(!guessed(kind) && guessed(other), "{asked:?}");
        }
    }

    #[tokio::test]
    async fn settings_are_small_and_from_public_addresses() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            // The first page is as long as a page can be, and the second has one letter more.
            for length in [262_144, 262_145] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = stream.read(&mut [0; 4096]).await;
                let head = format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {length}\r\n\r\n");
                let _ = stream.write_all((head + &"x".repeat(length)).as_bytes()).await;
            }
        });
        let address = Url::parse(&address).unwrap();
        assert_eq!(Network::new().page(address.clone()).await, None);
        let near = Network {
            public: |_| true,
            resolver: None,
        };
        assert_eq!(near.page(address.clone()).await.map(|page| page.len()), Some(262_144));
        assert_eq!(near.page(address).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn silent_places_are_given_up() {
        let web = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dns = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut server = NameServerConfig::udp([127, 0, 0, 1].into());
        server.connections[0].port = dns.local_addr().unwrap().port();
        let config = ResolverConfig::from_name_servers(vec![server]);
        let mut builder = TokioResolver::builder_with_config(config, TokioRuntimeProvider::default());
        builder.options_mut().timeout = Duration::from_secs(60);
        let near = Network {
            public: |_| true,
            resolver: builder.build().ok(),
        };
        let start = Instant::now();
        let address = Url::parse(&format!("http://{}/", web.local_addr().unwrap())).unwrap();
        assert_eq!(near.page(address).await, None);
        assert_eq!(start.elapsed().as_secs(), 8);
        assert_eq!(near.places("_imaps._tcp.example.org.".into()).await, []);
        assert_eq!(start.elapsed().as_secs(), 16);
        assert_eq!(near.mail_hosts("example.org.".into()).await, [""; 0]);
        assert_eq!(start.elapsed().as_secs(), 24);
        // The questions did arrive.
        assert!(dns.try_recv(&mut [0; 512]).is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_mail_server_is_given_up() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Server {
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            security: Security::StartTls,
            login: Login::Address,
        };
        let start = tokio::time::Instant::now();
        assert!(!Network::new().answers(server, Kind::Imap).await);
        assert_eq!(start.elapsed().as_secs(), 8);
    }
}
