use super::{
    made_up::{MadeFolder, MadeUp, Mail, State as Made, ALL_MAIL, NAME, PASSWORD, TOKEN},
    *,
};
use crate::setup::{Login, Security};
use tokio::{io::AsyncReadExt, net::TcpListener};

async fn opened(server: &MadeUp) -> Imap {
    let mut imap = server.connect().await.unwrap();
    imap.open(ALL_MAIL, None).await.unwrap();
    imap
}

/// A server with each way to learn about changes.
fn kinds(count: u32) -> [Made; 3] {
    let mut all = [Made::gmail(count), Made::gmail(count), Made::gmail(count)];
    all[1].qresync = true;
    (all[2].condstore, all[2].gmail, all[2].idle) = (false, false, false);
    all
}

#[tokio::test]
async fn everything_is_read_and_only_reading_commands_arrive() {
    for made in kinds(30) {
        let (gmail, qresync) = (made.gmail, made.qresync);
        let server = MadeUp::start(made).await;
        let mut imap = server.connect().await.unwrap();
        assert_eq!((imap.offers().gmail, imap.offers().qresync), (gmail, qresync));
        let folders = imap.folders().await.unwrap();
        let all = folders.iter().find(|f| f.role == Some(Role::All)).unwrap();
        assert_eq!(
            (all.path.as_str(), all.opens, all.separator),
            (ALL_MAIL, true, Some('/'))
        );
        assert!(!folders.iter().find(|f| f.path == "[Gmail]").unwrap().opens);

        let open = imap.open(ALL_MAIL, None).await.unwrap();
        assert_eq!((open.uid_validity, open.exists, open.since), (7, 30, None));
        assert_eq!(open.mod_seq.is_some(), imap.offers().condstore);
        let numbers = imap.numbers().await.unwrap();
        assert_eq!(numbers, (1..=30).map(|n| n * 2).collect::<Vec<_>>());

        let details = imap.details(&numbers).await.unwrap();
        assert_eq!(
            (details.got.len(), details.refused.len(), details.missing.len()),
            (30, 0, 0)
        );
        let first = &details.got[0];
        assert_eq!((first.uid, first.received), (2, 837_596_665));
        assert_eq!(first.size as usize, Mail::new(2).body.len());
        match &first.gmail {
            Some(found) => {
                assert!(gmail);
                assert_eq!((found.id, found.thread), (Mail::new(2).id, Mail::new(2).thread));
                assert_eq!(found.labels, ["\\Inbox", "Trip \"plans\""]);
            }
            None => assert!(!gmail),
        }

        let mut bodies = vec![];
        let messages = imap
            .messages(&numbers, |uid, body| {
                bodies.push((uid, body.to_vec()));
                true
            })
            .await
            .unwrap();
        assert_eq!(messages, Messages::default());
        assert_eq!(bodies.len(), 30);
        assert!(bodies.iter().all(|(uid, body)| *body == Mail::new(*uid).body));
        assert_eq!(imap.states().await.unwrap().changed.len(), 30);
        imap.round = Duration::from_millis(20);
        assert_eq!(imap.wait().await, Ok(false));

        for command in &server.state().commands {
            let starts = [
                "CAPABILITY",
                "AUTHENTICATE PLAIN",
                "ENABLE QRESYNC",
                "LIST ",
                "EXAMINE ",
                "UID SEARCH ALL",
                "UID FETCH ",
                "IDLE",
                "NOOP",
            ];
            assert!(starts.iter().any(|start| command.starts_with(start)), "{command}");
            assert!(!command.contains("BODY["), "{command}");
        }
    }
}

#[tokio::test]
async fn changes_and_deletions_made_elsewhere_arrive() {
    for made in kinds(20) {
        let server = MadeUp::start(made).await;
        let mut imap = server.connect().await.unwrap();
        let before = imap.open(ALL_MAIL, None).await.unwrap();
        server.change(ALL_MAIL, 10, |mail| mail.flags.push("\\Seen".into()));
        server.delete(ALL_MAIL, 12);
        let known = before.mod_seq.map(|mod_seq| Known {
            uid_validity: before.uid_validity,
            mod_seq,
        });
        let after = imap.open(ALL_MAIL, known).await.unwrap();
        let changes = match after.since {
            Some(since) => {
                assert!(imap.offers().qresync);
                assert_eq!(since.gone, std::slice::from_ref(&(12..=12)));
                since.changes
            }
            None => match known {
                Some(known) => imap.changes_since(known.mod_seq).await.unwrap(),
                None => imap.states().await.unwrap(),
            },
        };
        let changed = changes.changed.iter().find(|state| state.uid == 10).unwrap();
        assert_eq!(changed.flags, ["\\Seen"]);
        assert_eq!(changes.changed.len(), if known.is_some() { 1 } else { 19 });
        assert!(changes.unread.is_empty() && !changes.lost);
        assert!(!imap.numbers().await.unwrap().contains(&12));
    }
}

#[tokio::test]
async fn a_renumbered_folder_gives_no_changes() {
    for made in kinds(5) {
        let server = MadeUp::start(made).await;
        let mut imap = server.connect().await.unwrap();
        server.state().folder(ALL_MAIL).validity = 8;
        let known = Known {
            uid_validity: 7,
            mod_seq: 1,
        };
        let open = imap.open(ALL_MAIL, Some(known)).await.unwrap();
        assert_eq!((open.uid_validity, open.since), (8, None));
    }
}

/// Reads all of All Mail once.
async fn read_all(server: &MadeUp) -> Result<(Vec<u32>, Details, Vec<u32>), ImapError> {
    let mut imap = server.connect().await?;
    let known = Known {
        uid_validity: 7,
        mod_seq: 1,
    };
    imap.open(ALL_MAIL, Some(known)).await?;
    let numbers = imap.numbers().await?;
    let details = imap.details(&numbers).await?;
    let mut bodies = vec![];
    let messages = imap
        .messages(&numbers, |uid, body| {
            assert_eq!(body, Mail::new(uid).body);
            bodies.push(uid);
            true
        })
        .await?;
    assert_eq!(messages, Messages::default());
    Ok((numbers, details, bodies))
}

#[tokio::test]
async fn a_cut_at_any_place_is_an_error_to_try_again() {
    for qresync in [false, true] {
        let mut made = Made::gmail(6);
        made.qresync = qresync;
        let server = MadeUp::start(made).await;
        let whole = read_all(&server).await.unwrap();
        assert_eq!((whole.0.len(), whole.1.got.len(), whole.2.len()), (6, 6, 6));
        let mut cuts = 0;
        for at in (0..).step_by(37) {
            server.state().cut = Some(at);
            match read_all(&server).await {
                Err(error) => assert!(error.retries(), "cut at {at}: {error}"),
                Ok(read) => {
                    assert_eq!(read, whole, "cut at {at}");
                    break;
                }
            }
            cuts += 1;
        }
        assert!(cuts > 30, "{cuts}");
    }
}

#[tokio::test]
async fn a_hidden_all_mail_is_not_guessed() {
    let mut made = Made::gmail(0);
    made.folders.retain(|f| f.path != ALL_MAIL);
    made.folders.push(MadeFolder::new("All Mail", "\\HasNoChildren", 0));
    made.folders.push(MadeFolder::new("Sent", "\\HasNoChildren", 0));
    let server = MadeUp::start(made).await;
    let mut imap = server.connect().await.unwrap();
    let folders = imap.folders().await.unwrap();
    assert!(folders
        .iter()
        .all(|f| f.role != Some(Role::All) && f.role != Some(Role::Sent)));
    assert_eq!(imap.open(ALL_MAIL, None).await, Err(ImapError::Rejected));
    // A refusal leaves the connection usable.
    assert_eq!(imap.open("INBOX", None).await.map(|open| open.exists), Ok(0));
}

#[tokio::test]
async fn folder_names_are_kept_as_written_and_shown_decoded() {
    let mut made = Made::gmail(0);
    let path = "Gr&APYA3w-e \"x\" \\y";
    made.folders.push(MadeFolder::new(path, "\\HasNoChildren", 2));
    let server = MadeUp::start(made).await;
    let mut imap = server.connect().await.unwrap();
    let folders = imap.folders().await.unwrap();
    let found = folders.iter().find(|f| f.path == path).unwrap();
    assert_eq!(found.name, "Gr\u{f6}\u{df}e \"x\" \\y");
    assert_eq!(imap.open(path, None).await.map(|open| open.exists), Ok(2));
}

#[tokio::test]
async fn labels_can_be_quoted_escaped_literal_or_encoded() {
    let mut made = Made::gmail(1);
    made.folder(ALL_MAIL).mail.get_mut(&2).unwrap().labels = [
        "\\Inbox",
        "\"\\\\Starred\"",
        "Plain",
        "\"a (b) \\\"c\\\"\"",
        "{7}\r\nx) \r\ny\"",
        "Gr&APYA3w-e",
        "[Imap]/Drafts",
    ]
    .map(String::from)
    .to_vec();
    let server = MadeUp::start(made).await;
    let mut imap = opened(&server).await;
    let details = imap.details(&[2]).await.unwrap();
    assert_eq!(
        details.got[0].gmail.as_ref().unwrap().labels,
        [
            "\\Inbox",
            "\\Starred",
            "Plain",
            "a (b) \"c\"",
            "x) \r\ny\"",
            "Gr\u{f6}\u{df}e",
            "[Imap]/Drafts"
        ]
    );
}

#[tokio::test]
async fn a_refused_message_is_found_and_the_rest_arrives() {
    let mut made = Made::gmail(60);
    made.refused = [40, 90].into();
    let server = MadeUp::start(made).await;
    let mut imap = opened(&server).await;
    let numbers = imap.numbers().await.unwrap();
    let details = imap.details(&numbers).await.unwrap();
    assert_eq!((details.got.len(), details.missing.len()), (58, 0));
    assert_eq!(details.refused, [40, 90]);
    let mut count = 0;
    let messages = imap
        .messages(&numbers, |_, _| {
            count += 1;
            true
        })
        .await
        .unwrap();
    assert_eq!((count, messages.refused, messages.missing.len()), (58, vec![40, 90], 0));
    // It is not refused forever.
    server.state().refused.clear();
    assert_eq!(imap.details(&[40]).await.unwrap().got.len(), 1);
}

#[tokio::test]
async fn a_server_that_refuses_everything_is_not_asked_for_each_message() {
    let mut made = Made::gmail(200);
    made.refused = (1..=200).map(|n| n * 2).collect();
    let server = MadeUp::start(made).await;
    let mut imap = opened(&server).await;
    let numbers = imap.numbers().await.unwrap();
    let details = imap.details(&numbers).await.unwrap();
    assert_eq!(details.refused.len(), MOST_REFUSED);
    assert_eq!(details.missing.len(), 200 - MOST_REFUSED);
    assert!(server.state().commands.len() < 100);
}

#[tokio::test]
async fn replies_read_only_in_part_are_noticed() {
    for qresync in [false, true] {
        let mut made = Made::gmail(10);
        made.qresync = qresync;
        let server = MadeUp::start(made).await;
        let mut imap = server.connect().await.unwrap();
        imap.open(ALL_MAIL, None).await.unwrap();
        for uid in [4, 6, 8] {
            server.change(ALL_MAIL, uid, |mail| mail.flags.push("\\Seen".into()));
        }
        server.state().partial = [4].into();
        server.state().broken = [6].into();
        let known = Known {
            uid_validity: 7,
            mod_seq: 1,
        };
        let changes = match imap.open(ALL_MAIL, Some(known)).await.unwrap().since {
            Some(since) => since.changes,
            None => imap.changes_since(1).await.unwrap(),
        };
        assert_eq!(changes.changed.len(), 1);
        assert_eq!((changes.unread, changes.lost), (vec![4], true));

        let details = imap.details(&[2, 4, 6, 8, 99]).await.unwrap();
        assert_eq!(details.got.iter().map(|d| d.uid).collect::<Vec<_>>(), [2, 8]);
        assert_eq!(details.missing, [4, 6, 99]);
        let messages = imap.messages(&[2, 6], |uid, _| uid == 2).await.unwrap();
        assert_eq!(messages.missing, [6]);
    }
}

#[tokio::test]
async fn nothing_more_is_loaded_after_take_says_stop() {
    let server = MadeUp::start(Made::gmail(60)).await;
    let mut imap = opened(&server).await;
    let numbers = imap.numbers().await.unwrap();
    let mut count = 0;
    let stopped = imap.messages(&numbers, |_, _| {
        count += 1;
        false
    });
    assert_eq!(stopped.await, Err(ImapError::Lost));
    assert_eq!(count, 1);
    assert_eq!(imap.numbers().await, Err(ImapError::Lost));
}

#[tokio::test]
async fn a_wait_that_is_stopped_leaves_the_connection_good() {
    for idle in [true, false] {
        let mut made = Made::gmail(3);
        made.idle = idle;
        let server = MadeUp::start(made).await;
        let mut imap = opened(&server).await;
        assert_eq!(imap.wait_until(async {}).await, Ok(false));
        assert_eq!(imap.numbers().await.map(|all| all.len()), Ok(3));
    }
}

#[tokio::test]
async fn a_message_that_is_too_large_is_not_loaded() {
    let mut made = Made::gmail(3);
    made.folder(ALL_MAIL).mail.get_mut(&4).unwrap().size = Some(MOST_MESSAGE + 1);
    let server = MadeUp::start(made).await;
    let mut imap = opened(&server).await;
    let mut got = vec![];
    let messages = imap
        .messages(&[2, 4, 6], |uid, _| {
            got.push(uid);
            true
        })
        .await
        .unwrap();
    assert_eq!((got, messages.too_large), (vec![2, 6], vec![4]));
    let bodies = server
        .state()
        .commands
        .iter()
        .filter(|c| c.contains("BODY"))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(bodies, ["UID FETCH 2,6 (UID BODY.PEEK[])"]);
}

#[tokio::test]
async fn an_empty_text_for_a_message_with_a_size_did_not_arrive() {
    let mut made = Made::gmail(2);
    made.answers = vec![("UID FETCH 2 (UID BODY", "* 1 FETCH (UID 2 BODY[] \"\")\r\n".to_string())];
    let server = MadeUp::start(made).await;
    let mut imap = opened(&server).await;
    let messages = imap.messages(&[2], |_, _| panic!("nothing to store")).await.unwrap();
    assert_eq!(messages.missing, [2]);
}

#[test]
fn the_words_of_a_server_are_told_apart() {
    let busy = Some(ImapError::Server(CheckError::Busy));
    for (said, expected) in [
        (
            "Maximum number of connections from user+IP exceeded (mail_max_userip_connections=10)",
            busy,
        ),
        ("NO [LIMIT] Rate limit exceeded", busy),
        ("[UNAVAILABLE] bandwidth limit", busy),
        ("Too many simultaneous connections. (Failure)", busy),
        ("Too many commands", busy),
        ("Account exceeded command or bandwidth limits.", Some(ImapError::Limit)),
        ("NO [OVERQUOTA] Quota", Some(ImapError::Limit)),
        ("FETCH failed", None),
    ] {
        assert_eq!(trouble(said.as_bytes(), ""), expected, "{said}");
    }
    // The name of a folder, as the server writes it and as people read it.
    for (said, folder) in [
        ("NO Mailbox doesn't exist: Limits exceeded", "Limits exceeded"),
        ("NO Unknown Mailbox: Too many &- more", "Too many &- more"),
        ("NO Unknown Mailbox: Too many & more", "Too many &- more"),
    ] {
        assert_eq!(trouble(said.as_bytes(), folder), None, "{said}");
    }
}

#[tokio::test]
async fn a_folder_with_such_words_in_its_name_is_only_refused() {
    let mut made = Made::gmail(0);
    made.answers = vec![("EXAMINE", "NO Mailbox does not exist: Bandwidth limit".into())];
    let server = MadeUp::start(made).await;
    let mut imap = server.connect().await.unwrap();
    assert_eq!(imap.open("Bandwidth limit", None).await, Err(ImapError::Rejected));
}

#[tokio::test]
async fn only_a_goodbye_about_a_fetch_is_about_a_message() {
    for (said, error) in [
        ("FETCH failed", ImapError::Unreadable),
        ("Fetch Failed: Internal error occurred.", ImapError::Unreadable),
        ("FETCH failed [UNAVAILABLE]", CheckError::Busy.into()),
        ("FETCH failed: bandwidth limit", ImapError::Limit),
        ("Server shutting down.", ImapError::Lost),
        ("Shutting down, a FETCH failed", ImapError::Lost),
    ] {
        let mut made = Made::gmail(3);
        made.answers = vec![("UID FETCH", format!("* BYE {said}\r\n"))];
        let server = MadeUp::start(made).await;
        let mut imap = opened(&server).await;
        assert_eq!(imap.details(&[2]).await.unwrap_err(), error, "{said}");
    }
}

#[tokio::test]
async fn a_limit_on_messages_is_followed_to_the_oldest() {
    for qresync in [false, true] {
        let mut made = Made::gmail(30);
        made.qresync = qresync;
        made.message_limit = Some(8);
        let server = MadeUp::start(made).await;
        let mut imap = opened(&server).await;
        assert_eq!(imap.numbers().await, Ok((1..=30).map(|n| n * 2).collect()));
        assert_eq!(imap.states().await.unwrap().changed.len(), 30);
        assert_eq!(imap.changes_since(0).await.unwrap().changed.len(), 30);
    }
}

#[tokio::test]
async fn a_server_that_refuses_idle_is_asked_with_noop() {
    let mut made = Made::gmail(3);
    made.no_idle = true;
    let server = MadeUp::start(made).await;
    let mut imap = opened(&server).await;
    imap.round = Duration::from_millis(20);
    assert_eq!(imap.wait().await, Ok(false));
    assert!(!imap.offers().idle);
    server.arrive(ALL_MAIL);
    assert_eq!(imap.wait().await, Ok(true));
    assert_eq!(server.state().commands.last().map(String::as_str), Some("NOOP"));
}

#[tokio::test]
async fn a_command_without_data_is_given_up_and_one_with_data_is_not() {
    let mut made = Made::gmail(30);
    made.answers = vec![("UID SEARCH", "* OK still here\r\n".to_string())];
    let server = MadeUp::start(made).await;
    let mut imap = opened(&server).await;
    // No time at all, so that only data keeps a command going.
    imap.longest = Duration::ZERO;
    assert_eq!(imap.states().await.unwrap().changed.len(), 30);
    assert_eq!(imap.numbers().await, Err(ImapError::Server(CheckError::TooSlow)));
}

#[tokio::test]
async fn each_problem_has_its_error() {
    let server = MadeUp::start(Made::gmail(3)).await;
    let (connector, at) = (server.connector(), server.server());
    let sign_in = |auth| Imap::connect(&connector, &at, NAME, auth);
    assert!(sign_in(Auth::Token(TOKEN)).await.is_ok());
    let wrong = sign_in(Auth::Password("guess")).await.unwrap_err();
    assert_eq!(wrong, ImapError::Server(CheckError::Refused));
    let old = sign_in(Auth::Token("old-token")).await.unwrap_err();
    assert_eq!(old, ImapError::Token);
    assert!(!wrong.retries() && !old.retries());
    server.state().full = true;
    for auth in [Auth::Password(PASSWORD), Auth::Token(TOKEN)] {
        let full = sign_in(auth).await.unwrap_err();
        assert_eq!(full, ImapError::Server(CheckError::Busy));
        assert!(full.retries());
    }
    server.state().full = false;
    let mut imap = opened(&server).await;
    server.state().over_limit = true;
    let limit = imap.details(&[2]).await.unwrap_err();
    assert_eq!(limit, ImapError::Limit);
    assert!(limit.retries());
}

#[tokio::test]
async fn hostile_replies_end_with_an_error() {
    let long = "x".repeat(20 << 20);
    for (command, answer) in [
        // Without an answer, the folder must not look empty.
        ("UID SEARCH", String::new()),
        ("UID SEARCH", "* SEARCH 2 four\r\n".to_string()),
        ("UID SEARCH", format!("* SEARCH {long}\r\n")),
        ("UID SEARCH", "* 1 FETCH (BODY[] {999999999999}\r\n".to_string()),
    ] {
        let mut made = Made::gmail(3);
        made.answers = vec![(command, answer)];
        let server = MadeUp::start(made).await;
        let mut imap = opened(&server).await;
        assert_eq!(imap.numbers().await, Err(ImapError::Server(CheckError::Unexpected)));
    }
}

#[tokio::test]
async fn a_server_that_says_nothing_is_given_up() {
    for idle in [false, true] {
        let mut made = Made::gmail(3);
        made.idle = idle;
        let server = MadeUp::start(made).await;
        let mut imap = opened(&server).await;
        server.state().mute = true;
        // Nothing arrives from here on, so the clock can jump.
        tokio::time::pause();
        let start = Instant::now();
        assert_eq!(imap.wait().await, Err(ImapError::Server(CheckError::TooSlow)));
        assert!(start.elapsed() < ROUND + read::PATIENCE * 2);
        // What it would say now cannot be matched to a question.
        assert_eq!(imap.numbers().await, Err(ImapError::Lost));
        tokio::time::resume();
    }
}

#[tokio::test]
async fn new_mail_is_noticed_within_a_round() {
    assert!(ROUND < Duration::from_secs(60));
    // IDLE that tells at once, IDLE that tells only when it ends, and no IDLE.
    for (idle, quiet) in [(true, false), (true, true), (false, false)] {
        let mut made = Made::gmail(3);
        (made.idle, made.quiet) = (idle, quiet);
        let server = MadeUp::start(made).await;
        let mut imap = opened(&server).await;
        imap.round = Duration::from_millis(20);
        assert_eq!(imap.wait().await, Ok(false));
        if idle && !quiet {
            // Told at once, so a long round ends early.
            imap.round = ROUND;
        }
        server.arrive(ALL_MAIL);
        assert_eq!(imap.wait().await, Ok(true), "{idle} {quiet}");
        assert_eq!(imap.numbers().await.map(|all| all.len()), Ok(4));
    }
}

#[tokio::test]
async fn news_during_another_command_is_kept() {
    let mut made = Made::gmail(3);
    made.answers = vec![("UID FETCH 1:*", "* 4 EXISTS\r\n".to_string())];
    let server = MadeUp::start(made).await;
    let mut imap = opened(&server).await;
    assert_eq!(imap.changes_since(1).await, Ok(Changes::default()));
    assert_eq!(imap.wait().await, Ok(true));
}

#[tokio::test]
async fn the_password_only_goes_to_a_verified_server() {
    let server = MadeUp::start(Made::gmail(1)).await;
    for auth in [Auth::Password(PASSWORD), Auth::Token(TOKEN)] {
        let found = Imap::connect(&Connector::default(), &server.server(), NAME, auth).await;
        assert_eq!(found.unwrap_err(), ImapError::Server(CheckError::Certificate));
    }
    assert!(server.state().commands.is_empty());

    // A server without encryption.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let heard = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = stream.write_all(b"* OK ready\r\n").await;
        let mut all = vec![];
        let _ = stream.read_to_end(&mut all).await;
        all
    });
    let plain = Server {
        host: "127.0.0.1".into(),
        port,
        security: Security::Tls,
        login: Login::Address,
    };
    let found = Imap::connect(&server.connector(), &plain, NAME, Auth::Password(PASSWORD)).await;
    assert_eq!(found.unwrap_err(), ImapError::Server(CheckError::NoEncryption));
    let heard = String::from_utf8_lossy(&heard.await.unwrap()).into_owned();
    assert!(!heard.contains(PASSWORD) && !heard.contains(NAME) && !heard.contains("AUTH"));

    // A name or password that could add a command of its own.
    for (name, password) in [("a\r\nh9 DELETE x", "x"), ("a", "x\ny"), ("", "x")] {
        let found = Imap::connect(&server.connector(), &server.server(), name, Auth::Password(password)).await;
        assert_eq!(found.unwrap_err(), ImapError::Server(CheckError::Characters));
    }
}

#[test]
fn only_reading_commands_are_let_through() {
    for good in [
        "h1 CAPABILITY",
        "h1 ENABLE QRESYNC",
        "h2 EXAMINE \"x\" (CONDSTORE)",
        "h3 UID FETCH 1:* (UID BODY.PEEK[])",
        "h4 UID FETCH 1 (RFC822.SIZE)",
        "h5 IDLE",
        "h5 NOOP",
        "DONE",
        "h6 UID SEARCH ALL",
        "h6 UID SEARCH UID 1:41",
        "h7 LIST \"\" \"*\"",
    ] {
        assert!(only_reads(good), "{good}");
    }
    for bad in [
        "h1 SELECT \"x\"",
        "h1 UID STORE 1 +FLAGS (\\Seen)",
        "h1 STORE 1 FLAGS ()",
        "h1 UID FETCH 1 (BODY[])",
        "h1 UID FETCH 1 (RFC822)",
        "h1 UID FETCH 1 (BINARY[])",
        "h1 uid fetch 1 body[text]",
        "h1 EXAMINE x\rh2 DELETE y",
        "h1 EXAMINE x\nh2 DELETE y",
        "h1 UID SEARCH UID 1:41 UID 1",
        "h1 UID MOVE 1 x",
        "h1 UID COPY 1 x",
        "h1 UID EXPUNGE 1",
        "h1 EXPUNGE",
        "h1 CLOSE",
        "h1 APPEND x {3}",
        "h1 DELETE x",
        "h1 CREATE x",
        "h1 RENAME x y",
        "h1 LOGOUT",
        "EXPUNGE",
        "",
    ] {
        assert!(!only_reads(bad), "{bad}");
    }
}

#[test]
fn ranges_are_short_and_never_cover_a_number_that_is_not_wanted() {
    assert_eq!(ranges(&[2, 3, 4, 6, 9, 10]), "2:4,6,9:10");
    assert_eq!(
        ranges(&[u32::MAX - 1, u32::MAX]),
        format!("{}:{}", u32::MAX - 1, u32::MAX)
    );
    assert_eq!(ranges(&[12]), "12");
}
