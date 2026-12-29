//! Which conversation a message belongs to.

use crate::Parsed;

/// The conversations of one account, by their ids in the database.
pub trait Lookup {
    type Error;
    /// The conversation with Gmail's own id.
    fn by_gmail_id(&self, id: u64) -> Result<Option<i64>, Self::Error>;
    /// The conversations with a message that has one of these Message-IDs, or refers to one of them. The oldest comes first.
    fn by_message_ids(&self, ids: &[&str]) -> Result<Vec<i64>, Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Placement {
    New,
    Existing(i64),
    /// The message links several conversations, which become one.
    Join {
        keep: i64,
        others: Vec<i64>,
    },
}

/// `gmail_id` is Gmail's conversation id, which decides alone. Other accounts have none, and use Message-ID, In-Reply-To, and
/// References. The subject is never used, because unrelated messages often share one.
pub fn conversation_for<L: Lookup + ?Sized>(
    message: &Parsed,
    gmail_id: Option<u64>,
    lookup: &L,
) -> Result<Placement, L::Error> {
    if let Some(id) = gmail_id {
        return Ok(lookup.by_gmail_id(id)?.map_or(Placement::New, Placement::Existing));
    }
    let ids: Vec<&str> = message
        .message_id
        .iter()
        .chain(&message.references)
        .map(String::as_str)
        .collect();
    let mut found = lookup.by_message_ids(&ids)?.into_iter();
    Ok(match (found.next(), found.collect::<Vec<_>>()) {
        (None, _) => Placement::New,
        (Some(only), others) if others.is_empty() => Placement::Existing(only),
        (Some(keep), others) => Placement::Join { keep, others },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;
    use std::{cell::RefCell, convert::Infallible};

    /// Each message: its conversation, Gmail's id for that, its Message-ID, and what it refers to.
    type Known = (i64, Option<u64>, Vec<String>);
    #[derive(Default)]
    struct Account(RefCell<Vec<Known>>);

    impl Lookup for Account {
        type Error = Infallible;
        fn by_gmail_id(&self, id: u64) -> Result<Option<i64>, Infallible> {
            Ok(self.0.borrow().iter().find(|m| m.1 == Some(id)).map(|m| m.0))
        }
        fn by_message_ids(&self, ids: &[&str]) -> Result<Vec<i64>, Infallible> {
            let messages = self.0.borrow();
            let linked = messages
                .iter()
                .filter(|m| m.2.iter().any(|id| ids.contains(&id.as_str())));
            let mut found: Vec<i64> = linked.map(|m| m.0).collect();
            found.sort();
            found.dedup();
            Ok(found)
        }
    }

    impl Account {
        fn receive(&self, headers: &str, gmail_id: Option<u64>) -> Placement {
            let message = parse(format!("{headers}Subject: Lunch\r\n\r\nHello").as_bytes());
            let placement = conversation_for(&message, gmail_id, self).unwrap();
            let mut messages = self.0.borrow_mut();
            let id = match &placement {
                Placement::New => messages.len() as i64 + 1,
                Placement::Existing(id) => *id,
                Placement::Join { keep, others } => {
                    for message in messages.iter_mut().filter(|m| others.contains(&m.0)) {
                        message.0 = *keep;
                    }
                    *keep
                }
            };
            let ids = message.message_id.into_iter().chain(message.references).collect();
            messages.push((id, gmail_id, ids));
            placement
        }
    }

    #[test]
    fn the_same_subject_alone_never_joins() {
        let account = Account::default();
        assert_eq!(account.receive("Message-ID: <a@x>\r\n", None), Placement::New);
        assert_eq!(account.receive("Message-ID: <b@x>\r\n", None), Placement::New);
        // Nothing to go by at all, and empty ids that look alike.
        for headers in [
            "",
            "",
            "Message-ID: <>\r\nReferences: <> <>\r\n",
            "Message-ID: <>\r\nIn-Reply-To: <>\r\n",
        ] {
            assert_eq!(account.receive(headers, None), Placement::New, "{headers}");
        }
    }

    #[test]
    fn replies_join_in_any_order() {
        let account = Account::default();
        assert_eq!(account.receive("Message-ID: <a@x>\r\n", None), Placement::New);
        let reply = "Message-ID: <b@x>\r\nIn-Reply-To: <a@x>\r\n";
        assert_eq!(account.receive(reply, None), Placement::Existing(1));
        // The reply came first.
        let account = Account::default();
        assert_eq!(account.receive(reply, None), Placement::New);
        assert_eq!(account.receive("Message-ID: <a@x>\r\n", None), Placement::Existing(1));
        // Two replies to a message that never came.
        let account = Account::default();
        assert_eq!(account.receive(reply, None), Placement::New);
        let other = "Message-ID: <c@x>\r\nReferences: <a@x>\r\n";
        assert_eq!(account.receive(other, None), Placement::Existing(1));
    }

    #[test]
    fn a_late_message_joins_the_conversations_it_links() {
        let account = Account::default();
        for id in ["a", "b", "c", "d"] {
            assert_eq!(
                account.receive(&format!("Message-ID: <{id}@x>\r\n"), None),
                Placement::New
            );
        }
        let late = "Message-ID: <e@x>\r\nReferences: <d@x>\r\n <b@x> <a@x>\r\n";
        let join = Placement::Join {
            keep: 1,
            others: vec![2, 4],
        };
        assert_eq!(account.receive(late, None), join);
        assert_eq!(account.receive("In-Reply-To: <b@x>\r\n", None), Placement::Existing(1));
        assert_eq!(account.receive("In-Reply-To: <c@x>\r\n", None), Placement::Existing(3));
    }

    #[test]
    fn gmail_decides_alone() {
        let account = Account::default();
        let id = Some(u64::MAX);
        assert_eq!(account.receive("Message-ID: <a@x>\r\n", id), Placement::New);
        // Gmail starts a new conversation when the subject changes, also for a reply.
        let reply = "Message-ID: <b@x>\r\nIn-Reply-To: <a@x>\r\n";
        assert_eq!(account.receive(reply, Some(7)), Placement::New);
        assert_eq!(account.receive("Message-ID: <c@x>\r\n", id), Placement::Existing(1));
    }
}
