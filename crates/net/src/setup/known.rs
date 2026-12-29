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
    Known { domains: &["fastmail.com", "fastmail.fm"], mail_hosts: &["messagingengine.com"], imap: "imap.fastmail.com", smtp: ("smtp.fastmail.com", 465), sign_in: SignIn::AppPassword },
];

pub fn by_domain(domain: &str) -> Option<Servers> {
    KNOWN.iter().find(|known| known.domains.contains(&domain)).map(servers)
}

/// The provider that receives the mail of a domain.
pub fn by_mail_host(host: &str) -> Option<Servers> {
    let ends = |end: &&str| host == *end || host.strip_suffix(end).is_some_and(|start| start.ends_with('.'));
    KNOWN
        .iter()
        .find(|known| known.mail_hosts.iter().any(ends))
        .map(servers)
}

/// How to sign in to a server that was found in another way.
pub fn sign_in(imap: &str) -> SignIn {
    KNOWN
        .iter()
        .find(|known| known.imap == imap)
        .map_or(SignIn::Password, |known| known.sign_in)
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
