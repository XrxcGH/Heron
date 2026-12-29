//! Providers that need no lookup.

use super::{Login, Security, Server, Servers, SignIn};

/// Its domains, the ends of its mail hosts, where mail is read and sent, and how people sign in.
struct Known {
    domains: &'static [&'static str],
    mail_hosts: &'static [&'static str],
    imap: &'static str,
    smtp: (&'static str, u16),
    sign_in: SignIn,
}

#[rustfmt::skip]
const KNOWN: &[Known] = &[
    Known { domains: &["gmail.com", "googlemail.com"], mail_hosts: &["google.com", "googlemail.com"], imap: "imap.gmail.com", smtp: ("smtp.gmail.com", 465), sign_in: SignIn::Google },
    Known { domains: &["outlook.com", "hotmail.com", "live.com", "msn.com"], mail_hosts: &["outlook.com"], imap: "outlook.office365.com", smtp: ("smtp.office365.com", 587), sign_in: SignIn::Microsoft },
    Known { domains: &["yahoo.com", "ymail.com", "rocketmail.com"], mail_hosts: &["yahoodns.net"], imap: "imap.mail.yahoo.com", smtp: ("smtp.mail.yahoo.com", 465), sign_in: SignIn::AppPassword },
    Known { domains: &["aol.com"], mail_hosts: &[], imap: "imap.aol.com", smtp: ("smtp.aol.com", 465), sign_in: SignIn::AppPassword },
    Known { domains: &["icloud.com", "me.com", "mac.com"], mail_hosts: &["icloud.com"], imap: "imap.mail.me.com", smtp: ("smtp.mail.me.com", 587), sign_in: SignIn::AppPassword },
    Known { domains: &["att.net", "ameritech.net", "bellsouth.net", "currently.com", "flash.net", "nvbell.net", "pacbell.net", "prodigy.net", "sbcglobal.net", "snet.net", "swbell.net", "wans.net"], mail_hosts: &[], imap: "imap.mail.att.net", smtp: ("smtp.mail.att.net", 465), sign_in: SignIn::AppPassword },
    Known { domains: &["fastmail.com", "fastmail.fm"], mail_hosts: &["messagingengine.com"], imap: "imap.fastmail.com", smtp: ("smtp.fastmail.com", 465), sign_in: SignIn::AppPassword },
];

pub fn by_domain(domain: &str) -> Option<Servers> {
    KNOWN.iter().find(|known| known.domains.contains(&domain)).map(servers)
}

/// The provider that receives the mail of a domain.
pub fn by_mail_host(host: &str) -> Option<Servers> {
    let ends = |end: &&str| host == *end || host.strip_suffix(end).is_some_and(|start| start.ends_with('.'));
    KNOWN.iter().find(|known| known.mail_hosts.iter().any(ends)).map(hosted)
}

/// `found`, or all servers of the provider that it reads mail from. A made-up pair must never send what signs in to one provider to a
/// server of someone else.
pub fn whole(found: Servers) -> Servers {
    KNOWN
        .iter()
        .find(|known| known.imap == found.imap.host)
        .map(hosted)
        .unwrap_or(found)
}

/// For an address in a domain of its own.
fn hosted(known: &Known) -> Servers {
    let mut servers = servers(known);
    // Apple wants the iCloud address, and not the one in the other domain.
    if known.domains.contains(&"icloud.com") {
        (servers.imap.login, servers.smtp.login) = (Login::Other, Login::Other);
    }
    servers
}

fn servers(known: &Known) -> Servers {
    let server = |host: &str, port| Server {
        host: host.into(),
        port,
        security: if port == 587 { Security::StartTls } else { Security::Tls },
        login: Login::Address,
    };
    Servers {
        imap: server(known.imap, 993),
        smtp: server(known.smtp.0, known.smtp.1),
        sign_in: known.sign_in,
    }
}
