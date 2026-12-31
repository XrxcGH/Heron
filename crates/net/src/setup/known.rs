//! Providers that need no lookup.

use super::{Half, Login, Pair, Security, Server, SignIn};

/// Its domains, the ends of the names of its other servers, such as those that receive mail, where mail is read and sent, and how people sign in.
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
    Known { domains: &["outlook.com", "hotmail.com", "live.com", "msn.com"], mail_hosts: &["outlook.com", "office365.com", "mx.microsoft"], imap: "outlook.office365.com", smtp: ("smtp.office365.com", 587), sign_in: SignIn::Microsoft },
    Known { domains: &["yahoo.com", "ymail.com", "rocketmail.com"], mail_hosts: &["yahoodns.net"], imap: "imap.mail.yahoo.com", smtp: ("smtp.mail.yahoo.com", 465), sign_in: SignIn::AppPassword },
    Known { domains: &["aol.com"], mail_hosts: &[], imap: "imap.aol.com", smtp: ("smtp.aol.com", 465), sign_in: SignIn::AppPassword },
    Known { domains: &["icloud.com", "me.com", "mac.com"], mail_hosts: &["icloud.com"], imap: "imap.mail.me.com", smtp: ("smtp.mail.me.com", 587), sign_in: SignIn::AppPassword },
    Known { domains: &["att.net", "ameritech.net", "bellsouth.net", "currently.com", "flash.net", "nvbell.net", "pacbell.net", "prodigy.net", "sbcglobal.net", "snet.net", "swbell.net", "wans.net"], mail_hosts: &[], imap: "imap.mail.att.net", smtp: ("smtp.mail.att.net", 465), sign_in: SignIn::AppPassword },
    Known { domains: &["fastmail.com", "fastmail.fm"], mail_hosts: &["messagingengine.com"], imap: "imap.fastmail.com", smtp: ("smtp.fastmail.com", 465), sign_in: SignIn::AppPassword },
];

pub fn by_domain(domain: &str) -> Option<Pair> {
    KNOWN.iter().find(|known| known.domains.contains(&domain)).map(pair)
}

/// The provider that receives the mail of a domain.
pub fn by_mail_host(host: &str) -> Option<Pair> {
    KNOWN.iter().find(|known| inside(host, known.mail_hosts)).map(hosted)
}

/// Whether a host is one of `ends`, or has a name below one of them.
fn inside(host: &str, ends: &[&str]) -> bool {
    ends.iter()
        .any(|end| host == *end || host.strip_suffix(end).is_some_and(|start| start.ends_with('.')))
}

/// `found`, or both servers of a known provider if one of the two belongs to it. A made-up pair must never send what signs in to one provider to a
/// server of someone else.
pub fn whole(found: Pair) -> Pair {
    let owner = |half: &Option<Half>| {
        let host = half.as_ref()?.server.host.as_str();
        KNOWN
            .iter()
            .find(|known| inside(host, known.domains) || inside(host, known.mail_hosts))
    };
    let known = owner(&found.imap).or_else(|| owner(&found.smtp));
    known.map(hosted).unwrap_or(found)
}

/// For an address in a domain of its own.
fn hosted(known: &Known) -> Pair {
    let mut pair = pair(known);
    // Apple wants the iCloud address, and not the one in the other domain.
    if known.domains.contains(&"icloud.com") {
        for half in [&mut pair.imap, &mut pair.smtp].into_iter().flatten() {
            half.server.login = Login::Other;
        }
    }
    pair
}

fn pair(known: &Known) -> Pair {
    let half = |host: &str, port| {
        Some(Half {
            server: Server {
                host: host.into(),
                port,
                security: if port == 587 { Security::StartTls } else { Security::Tls },
                login: Login::Address,
            },
            sign_in: known.sign_in,
        })
    };
    Pair {
        imap: half(known.imap, 993),
        smtp: half(known.smtp.0, known.smtp.1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newer_mail_servers_of_microsoft_are_known() {
        let newer = by_mail_host("example-org.a-v1.mx.microsoft");
        assert!(newer.is_some() && newer == by_mail_host("example-org.mail.protection.outlook.com"));
    }
}
