//! One sync: the three passes.

use crate::{Account, Credential, Event, Host, SyncError};
use heron_core::parse;
use heron_net::{
    imap::{Auth, Changes, Connector, Detail, Imap, ImapError, Known, Role, State},
    setup::CheckError,
};
use heron_store::{Arrived, Flags, MailError, Place, Refused, ServerFolder};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

/// Messages whose details are asked for before their texts.
const GROUP: usize = 200;
/// Events come at most this often, apart from the last ones.
const BETWEEN_EVENTS: Duration = Duration::from_millis(250);
/// A refused message is asked for again at the next sync, then after this long, and twice as long after each try.
const AGAIN: i64 = 5 * 60;
const LATEST: i64 = 24 * 60 * 60;
/// A message that was refused fewer times than this may be one that moved. Until it arrives, nothing is removed.
const PATIENT: u32 = 3;
//
// One rule holds after a broken connection and after a folder got new numbers: nothing old goes until its new copy is
// stored, and what was interrupted keeps its place in front. So removing is the third pass, which a sync that ends early
// never reaches and `hold` skips. What did not arrive is asked for first, alone. It moves to the end only after it was
// refused, or was alone when a connection ended, and only the server's own refusal ever lets removing go on without it.
/// Messages that one step of `finish_renumbering` looks at.
const FINISH: usize = 500;

/// Syncs the account once.
pub async fn sync_once<H: Host>(host: &H, connector: &Connector, account: &Account) -> Result<(), SyncError> {
    let mut imap = connect(host, connector, account).await?;
    let memory = &mut Memory::default();
    sync(host, &mut imap, account, Duration::MAX, memory).await.map(drop)
}

/// What the watch keeps from one sync to the next.
#[derive(Default)]
pub(crate) struct Memory {
    /// Folders whose first pass failed, by path.
    failed: BTreeMap<String, Failed>,
    /// How many syncs in a row a folder counted more messages than it listed, by path.
    short: BTreeMap<String, u32>,
    /// A message arrived, or the server answered for a group of them, so the waits start again.
    pub progressed: bool,
}

impl Memory {
    /// The person asks for a sync, so every folder gets another try.
    pub fn retry(&mut self) {
        self.failed.clear();
    }
}

struct Failed {
    times: u32,
    until: Instant,
    error: ImapError,
}

pub(crate) async fn connect<H: Host>(host: &H, connector: &Connector, account: &Account) -> Result<Imap, SyncError> {
    let mut fresh = false;
    loop {
        let credential = host.sign_in(fresh).await?;
        let auth = match &credential {
            Credential::Password(password) => Auth::Password(password),
            Credential::Token(token) => Auth::Token(token),
        };
        match Imap::connect(connector, &account.server, &account.name, auth).await {
            Err(ImapError::Token) if !fresh => fresh = true,
            other => return Ok(other?),
        }
    }
}

/// The folder to wait in, and what the sync saw there.
pub(crate) struct Seen {
    pub path: String,
    pub exists: Option<u32>,
    pub mod_seq: Option<u64>,
    /// There is more to download.
    pub more: bool,
    /// Something does not arrive again and again, so nothing is removed, and the person has to know.
    pub held: bool,
}

/// Downloads for about as long as `limit`, and at least one group. A first sync can take days, and mail that arrives
/// in the meantime is the newest, so it comes first in the next one.
pub(crate) async fn sync<H: Host>(
    host: &H,
    imap: &mut Imap,
    account: &Account,
    limit: Duration,
    memory: &mut Memory,
) -> Result<Seen, SyncError> {
    // A folder that is numbered again in the middle starts the sync over.
    for _ in 0..3 {
        if let Some(seen) = passes(host, imap, account, limit, memory).await? {
            return Ok(seen);
        }
    }
    Err(unexpected())
}

fn unexpected() -> SyncError {
    ImapError::Server(CheckError::Unexpected).into()
}

/// A folder between the passes.
struct Folder {
    id: i64,
    path: String,
    role: Option<String>,
    uid_validity: u32,
    /// To store when everything up to it is stored.
    mod_seq: Option<u64>,
    /// The numbers on the server, in order.
    server: Vec<u32>,
    gone: Vec<u32>,
    /// To download.
    wanted: Vec<u32>,
    /// Of those, the ones that did not arrive when a connection ended. Each is asked for alone.
    lost: Vec<u32>,
    /// And the ones that were refused, or that were alone when it ended. Each is asked for alone, after all else.
    suspect: Vec<u32>,
}

/// `None` if a folder was numbered again between the passes.
async fn passes<H: Host>(
    host: &H,
    imap: &mut Imap,
    account: &Account,
    limit: Duration,
    memory: &mut Memory,
) -> Result<Option<Seen>, SyncError> {
    let id = account.id;
    let kind = host.with(|store| {
        let found = store.accounts()?.into_iter().find(|one| one.id == id && !one.removing);
        found.map(|one| one.kind).ok_or(MailError::Removing)
    })?;
    let gmail = kind == "gmail";
    if gmail && !imap.offers().gmail {
        return Err(unexpected());
    }
    let mut report = Report::new(host);

    let mut listed = imap.folders().await?;
    listed.retain(|folder| folder.opens);
    // Elsewhere than at Gmail, such a folder holds second copies, and what is only there shows in no list.
    if !imap.offers().gmail {
        listed.retain(|folder| folder.role != Some(Role::All));
    }
    // Gmail with All Mail, where every message is there, in Spam, or in Trash.
    let all_mail = gmail && listed.iter().any(|folder| folder.role == Some(Role::All));
    // A list without these is not the whole list, and mail in folders that are missing is removed.
    if !all_mail && !listed.iter().any(|folder| folder.role == Some(Role::Inbox)) {
        return Err(unexpected());
    }
    if all_mail {
        listed.retain(|folder| matches!(folder.role, Some(Role::All | Role::Spam | Role::Trash)));
    }
    let listed: Vec<(String, Option<&str>)> = listed
        .into_iter()
        .map(|folder| (folder.path, folder.role.map(role_name)))
        .collect();

    // A folder that is no longer listed stays until the end, so that mail that moved is found first.
    let before = host.with(|store| store.folders(id))?;
    let mut both = listed.clone();
    for old in &before {
        if !listed.iter().any(|(path, _)| *path == old.path) {
            both.push((old.path.clone(), old.role.as_deref()));
        }
    }
    let both: Vec<(&str, Option<&str>)> = both.iter().map(|(path, role)| (path.as_str(), *role)).collect();
    let stored = host.with(|store| {
        store.set_folders(id, &both)?;
        store.folders(id)
    })?;
    report.folders(&before, &stored);

    // First pass.
    let role = if all_mail { "all" } else { "inbox" };
    let watched = listed.iter().find(|(_, found)| *found == Some(role));
    let mut seen = Seen {
        path: watched.map(|(path, _)| path.clone()).ok_or_else(unexpected)?,
        exists: None,
        mod_seq: None,
        more: false,
        held: false,
    };
    let mut plan = vec![];
    // Gmail keeps the id of a message that moves, so one that may be in a folder that stays closed is not removed.
    let mut hold = false;
    // Why the inbox, or All Mail, was not looked at.
    let mut unseen = None;
    let mut unfetched = false;
    for folder in &stored {
        if !listed.iter().any(|(path, _)| *path == folder.path) {
            continue;
        }
        let watched = folder.path == seen.path;
        // One that ended or stalled the connection is left out for a while, so that the others arrive. The inbox gets a
        // second try first, because a line that drops once must not delay new mail.
        let failed = memory.failed.get(&folder.path);
        let tries = if watched { 2 } else { 1 };
        if let Some(failed) = failed.filter(|one| one.times >= tries && Instant::now() < one.until) {
            hold = true;
            seen.held |= failed.times >= PATIENT;
            // One that failed again and again must not keep the account from ever being done.
            unfetched |= folder.uid_validity.is_none() && failed.times < 3;
            unseen = unseen.or(watched.then_some(failed.error));
            continue;
        }
        let looked = look(host, imap, folder, all_mail, &mut report).await;
        if let Err(SyncError::Imap(error)) = looked {
            // The daily limit says nothing about the folder.
            if error != ImapError::Limit {
                let times = failed.map_or(1, |one| one.times.saturating_add(1));
                // New mail arrives in the inbox, so that one never waits longer.
                let wait = match watched {
                    true => AGAIN,
                    false => (AGAIN << (times - 1).min(16)).min(LATEST),
                };
                let until = Instant::now() + Duration::from_secs(wait as u64);
                memory
                    .failed
                    .insert(folder.path.clone(), Failed { times, until, error });
            }
        }
        match looked? {
            Some((found, exists, mod_seq)) => {
                memory.failed.remove(&folder.path);
                if found.path == seen.path {
                    (seen.exists, seen.mod_seq) = (Some(exists), mod_seq);
                }
                // Fewer numbers than messages: some are not on the list, and they are not gone.
                // Once can be a message that left in that moment.
                let times = match found.server.len() < exists as usize {
                    true => memory
                        .short
                        .get(&folder.path)
                        .map_or(1, |times| times.saturating_add(1)),
                    false => 0,
                };
                memory.short.insert(folder.path.clone(), times);
                hold |= times > 0;
                seen.held |= times >= PATIENT;
                plan.push(found);
            }
            None => {
                // The server answered, so the folder is closed, and not left out any more.
                memory.failed.remove(&folder.path);
                hold |= gmail;
                seen.held |= gmail;
                unseen = unseen.or(watched.then_some(ImapError::Rejected));
            }
        }
        report.tick();
    }
    report.flush();

    // Second pass.
    plan.sort_by_key(|folder| rank(folder.role.as_deref()));
    let damaged = host.with(|store| store.damaged(id))?;
    let mut found = BTreeSet::new();
    for folder in &mut plan {
        for message in &damaged {
            let here = message.places.iter().find(|place| {
                place.folder == folder.id
                    && place.uid_validity == Some(folder.uid_validity)
                    && folder.server.binary_search(&place.server_uid).is_ok()
            });
            if let Some(place) = here {
                if found.insert(message.message) {
                    folder.wanted.push(place.server_uid);
                }
            }
        }
        let refused = refused(host, folder)?;
        let now = host.now();
        folder
            .wanted
            .retain(|uid| !refused.iter().any(|one| one.server_uid == *uid && !due(one, now)));
        // The newest first.
        folder.wanted.sort_unstable_by(|a, b| b.cmp(a));
        folder.wanted.dedup();
        let tries = |uid: &u32| {
            let found = refused.binary_search_by_key(uid, |one| one.server_uid);
            found.ok().map(|at| refused[at].tries)
        };
        folder.lost = folder
            .wanted
            .iter()
            .copied()
            .filter(|uid| tries(uid) == Some(0))
            .collect();
        let failed = |uid: &u32| tries(uid).is_some_and(|tries| tries > 0);
        folder.suspect = folder.wanted.iter().copied().filter(failed).collect();
        folder.wanted.retain(|uid| tries(uid).is_none());
    }
    let count = |folder: &Folder| folder.wanted.len() + folder.lost.len() + folder.suspect.len();
    report.total = plan.iter().map(count).sum();
    report.progress();
    let start = Instant::now();
    // The lost ones of each folder, each alone, then its groups. The suspects of all folders come last, so that one that
    // ends the connection holds up nothing else.
    let first = plan.iter().flat_map(|folder| {
        let lost = folder.lost.chunks(1).map(move |one| (folder, one, true));
        lost.chain(folder.wanted.chunks(GROUP).map(move |group| (folder, group, false)))
    });
    let last = plan
        .iter()
        .flat_map(|folder| folder.suspect.chunks(1).map(move |one| (folder, one, true)));
    let (mut opened, mut closed) = (None, vec![]);
    for (folder, group, alone) in first.chain(last) {
        if closed.contains(&folder.id) {
            report.done += group.len();
            continue;
        }
        if opened != Some(folder.id) {
            report.flush();
            match imap.open(&folder.path, None).await {
                // What moved there cannot be found now.
                Err(ImapError::Rejected) => {
                    hold = true;
                    closed.push(folder.id);
                    opened = None;
                    report.done += group.len();
                    continue;
                }
                Ok(open) if open.uid_validity != folder.uid_validity => return Ok(None),
                open => drop(open?),
            }
            opened = Some(folder.id);
        }
        if report.done > 0 && start.elapsed() >= limit {
            // What is left may be a message that moved.
            (seen.more, hold) = (true, true);
            break;
        }
        let done = report.done;
        let loaded = download(host, imap, account, gmail, all_mail, folder, group, alone, &mut report).await;
        memory.progressed |= report.done > done;
        loaded?;
    }
    report.flush();

    // Third pass.
    let mut refused_in = vec![];
    for folder in &plan {
        let mut refused = refused(host, folder)?;
        // One that has left the server never comes, so it holds nothing up.
        refused.retain(|one| folder.server.binary_search(&one.server_uid).is_ok());
        // A time below zero: the connection ended or the line was too slow, which is not the server's word. See `ended`.
        hold |= refused.iter().any(|one| one.tries < PATIENT || one.last < 0);
        seen.held |= refused.iter().any(stuck);
        refused_in.push(!refused.is_empty());
    }
    // A folder that was not looked at still keeps back what it kept back before. One that the server does not open can
    // stay so for long, so a message there that may have moved is said at once. One that was left out is soon tried again.
    for folder in host.with(|store| store.folders(id))? {
        let looked = plan.iter().any(|one| one.id == folder.id);
        if looked || !listed.iter().any(|(path, _)| *path == folder.path) {
            continue;
        }
        if let Some(uid_validity) = folder.uid_validity {
            let refused = host.with(|store| store.refused(folder.id, uid_validity))?;
            let left_out = memory.failed.contains_key(&folder.path);
            let found = refused
                .iter()
                .any(|one| stuck(one) || (!left_out && one.tries < PATIENT));
            (hold, seen.held) = (hold || found, seen.held || found);
        }
    }
    for folder in &plan {
        let (folder_id, uid_validity) = (folder.id, folder.uid_validity);
        if !hold && !folder.gone.is_empty() {
            let conversations = host.with(|store| {
                let found = store.conversations_at(folder_id, uid_validity, &folder.gone)?;
                let removed = store.remove_numbers(folder_id, uid_validity, &folder.gone)?;
                Ok(if removed > 0 { found } else { vec![] })
            })?;
            report.changed(conversations);
        }
        if let Some(mod_seq) = folder.mod_seq {
            host.with(|store| store.set_mod_seq(folder_id, uid_validity, mod_seq))?;
        }
    }
    if !hold {
        for (folder, refused) in plan.iter().zip(refused_in) {
            // A refused message may be one that was here under another number. Then this is the only copy that can be read,
            // so what was deleted in the meantime stays too, until the message arrives or leaves the server.
            while !refused && host.with(|store| store.finish_renumbering(folder.id, FINISH))? > 0 {
                report.lists = true;
            }
        }
        let listed: Vec<(&str, Option<&str>)> = listed.iter().map(|(path, role)| (path.as_str(), *role)).collect();
        let after = host.with(|store| {
            store.set_folders(id, &listed)?;
            store.folders(id)
        })?;
        report.folders(&stored, &after);
    }
    // Until nothing is left to download, there was no whole sync, and an empty folder may only be one not fetched yet.
    if let (false, Some(error)) = (seen.more, unseen) {
        return Err(error.into());
    }
    if seen.more || unfetched {
        host.with(|store| store.set_problem(id, None))?;
    } else {
        let time = host.now();
        host.with(|store| store.set_synced(id, time))?;
    }
    Ok(Some(seen))
}

/// The first pass for one folder, with the count and `mod_seq` that the server gave. `None` if the server does not open
/// it, and then it keeps its mail.
async fn look<H: Host>(
    host: &H,
    imap: &mut Imap,
    folder: &ServerFolder,
    labelled: bool,
    report: &mut Report<'_, H>,
) -> Result<Option<(Folder, u32, Option<u64>)>, SyncError> {
    let known = folder.uid_validity.zip(folder.mod_seq);
    let known = known.map(|(uid_validity, mod_seq)| Known { uid_validity, mod_seq });
    let open = match imap.open(&folder.path, known).await {
        Err(ImapError::Rejected) => return Ok(None),
        open => open?,
    };
    let (id, uid_validity) = (folder.id, open.uid_validity);
    let (have, refused) = host.with(|store| {
        store.set_uid_validity(id, uid_validity)?;
        let have = store.known_numbers(id, uid_validity)?;
        Ok((have, store.refused(id, uid_validity)?))
    })?;
    // A folder that had mail and now says it is empty is searched too. If both answers agree, it is believed, because
    // people do empty folders.
    let server = match open.exists == 0 && have.is_empty() {
        true => vec![],
        false => imap.numbers().await?,
    };
    let on_server = |uid: &u32| server.binary_search(uid).is_ok();
    let refused = refused.iter().map(|one| one.server_uid);
    let gone = have
        .iter()
        .copied()
        .chain(refused)
        .filter(|uid| !on_server(uid))
        .collect();
    let wanted = server
        .iter()
        .copied()
        .filter(|uid| have.binary_search(uid).is_err())
        .collect();

    let mut mod_seq = open.mod_seq;
    if have.iter().any(on_server) {
        let since = folder.mod_seq.filter(|_| folder.uid_validity == Some(uid_validity));
        // A server that stops counting changes, or counts from lower again, cannot say what changed.
        let back = since.is_some_and(|old| open.mod_seq.is_none_or(|now| now < old));
        let asked = match (open.since, since) {
            _ if back => imap.states().await,
            (Some(since), _) => Ok(since.changes),
            (None, Some(old)) if imap.offers().condstore => match open.mod_seq == Some(old) {
                true => Ok(Changes::default()),
                false => imap.changes_since(old).await,
            },
            _ => imap.states().await,
        };
        let asked = match asked {
            Ok(changes) if changes.lost => imap.states().await,
            asked => asked,
        };
        let mut changes = match asked {
            // One message can make a server refuse them all. Asking in smaller groups finds it.
            Err(ImapError::Rejected) => Changes {
                unread: have.clone(),
                ..Changes::default()
            },
            asked => asked?,
        };
        let mut complete = !changes.lost;
        changes
            .unread
            .retain(|uid| have.binary_search(uid).is_ok() && on_server(uid));
        if !changes.unread.is_empty() {
            let details = imap.details(&changes.unread).await?;
            complete &= details.refused.is_empty() && details.missing.is_empty();
            changes.changed.extend(details.got.into_iter().map(|one| State {
                uid: one.uid,
                flags: one.flags,
                labels: one.gmail.map(|gmail| gmail.labels).unwrap_or_default(),
            }));
        }
        // Otherwise the next sync asks for the same changes again.
        mod_seq = mod_seq.filter(|_| complete);
        report.changed(apply(host, id, uid_validity, labelled, &changes.changed)?);
    }
    let found = Folder {
        id,
        path: folder.path.clone(),
        role: folder.role.clone(),
        uid_validity,
        mod_seq,
        server,
        gone,
        wanted,
        lost: vec![],
        suspect: vec![],
    };
    Ok(Some((found, open.exists, open.mod_seq)))
}

/// Stores the flags and labels of known messages, and gives the conversations that changed.
fn apply<H: Host>(
    host: &H,
    folder: i64,
    uid_validity: u32,
    labelled: bool,
    states: &[State],
) -> Result<Vec<String>, SyncError> {
    if states.is_empty() {
        return Ok(vec![]);
    }
    let flags: Vec<(u32, Flags)> = states.iter().map(|one| (one.uid, flags(&one.flags))).collect();
    // Without All Mail, the folders say where a message is, and Gmail leaves out the label of the open one.
    let labels: Vec<(u32, Vec<String>)> = match labelled {
        true => states.iter().map(|one| (one.uid, one.labels.clone())).collect(),
        false => vec![],
    };
    host.with(|store| {
        let mut changed = store.set_flags(folder, uid_validity, &flags)?;
        changed.extend(store.set_labels(folder, uid_validity, &labels)?);
        store.conversations_at(folder, uid_validity, &changed)
    })
}

/// Loads these messages, and stores each one as it arrives. With `alone`, it is one that was lost or refused before.
#[allow(clippy::too_many_arguments)]
async fn download<H: Host>(
    host: &H,
    imap: &mut Imap,
    account: &Account,
    gmail: bool,
    labelled: bool,
    folder: &Folder,
    group: &[u32],
    alone: bool,
    report: &mut Report<'_, H>,
) -> Result<(), SyncError> {
    let done = report.done;
    let mut arrived_here = BTreeSet::new();
    let details = match imap.details(group).await {
        Ok(details) => details,
        Err(error) => return Err(ended(host, folder, group, &arrived_here, alone, error)),
    };
    let got: BTreeMap<u32, Detail> = details.got.into_iter().map(|one| (one.uid, one)).collect();
    let uids: Vec<u32> = group.iter().copied().filter(|uid| got.contains_key(uid)).collect();
    let (id, uid_validity) = (folder.id, folder.uid_validity);
    let mut failed = None;
    // shortcut: without All Mail, a Gmail message in several folders is loaded once for each. Look its Gmail id up
    // first when people stay without All Mail.
    let loaded = imap
        .messages(&uids, |uid, body| {
            let Some(detail) = got.get(&uid) else {
                return true;
            };
            let message = parse(body);
            let state = flags(&detail.flags);
            let arrived = Arrived {
                account: account.id,
                received: detail.received,
                gmail: detail.gmail.as_ref().filter(|_| gmail).map(|one| (one.id, one.thread)),
                uid_validity: Some(uid_validity),
                place: Place {
                    folder: id,
                    server_uid: Some(uid),
                    seen: state.seen,
                    flagged: state.flagged,
                    answered: state.answered,
                },
            };
            let labels = detail.gmail.as_ref().filter(|_| labelled);
            let labels = labels.map_or(&[][..], |one| &one.labels);
            let stored = host.with(|store| {
                store.add_message(&message, arrived, labels)?;
                store.conversations_at(id, uid_validity, &[uid])
            });
            match stored {
                Ok(conversations) => {
                    arrived_here.insert(uid);
                    report.changed(conversations);
                    report.done += 1;
                    report.tick();
                    true
                }
                Err(error) => {
                    failed = Some(error);
                    false
                }
            }
        })
        .await;
    if let Some(error) = failed {
        return Err(error);
    }
    let loaded = match loaded {
        Ok(loaded) => loaded,
        Err(error) => return Err(ended(host, folder, group, &arrived_here, alone, error)),
    };
    // One that was remembered and is too large never comes, so it must not hold anything up.
    if alone && !loaded.too_large.is_empty() {
        host.with(|store| {
            let have = store.known_numbers(id, uid_validity)?;
            let mut never = loaded.too_large.clone();
            never.retain(|uid| have.binary_search(uid).is_err());
            store.remove_numbers(id, uid_validity, &never)
        })?;
    }
    let time = host.now();
    let not_sent = [details.refused, details.missing, loaded.refused, loaded.missing].concat();
    if !not_sent.is_empty() {
        host.with(|store| {
            // One transaction each, so a repeat after an error counts some of them twice, which only delays them.
            not_sent
                .iter()
                .try_for_each(|&uid| store.add_refused(id, uid_validity, uid, time))
        })?;
    }
    // Also those that were refused or are too large.
    report.done = done + group.len();
    report.tick();
    Ok(())
}

/// The sync failed while `group` was loaded, and one of these messages may be why. Those of a group that did not arrive
/// are asked for alone next. One that was alone counts as refused, so that it waits and comes last. Only an answer of
/// the server about it, such as BAD, "FETCH failed", or a reply above the limit, can stop it from holding up removals.
fn ended<H: Host>(
    host: &H,
    folder: &Folder,
    group: &[u32],
    arrived: &BTreeSet<u32>,
    alone: bool,
    error: ImapError,
) -> SyncError {
    let answered = matches!(error, ImapError::Server(CheckError::Unexpected) | ImapError::Unreadable);
    // Busy is also NO [UNAVAILABLE], which a server in trouble says for every message.
    let silent = matches!(
        error,
        ImapError::Lost | ImapError::Server(CheckError::TooSlow | CheckError::Busy)
    );
    if !answered && !silent {
        return error.into();
    }
    let left: Vec<u32> = group.iter().copied().filter(|uid| !arrived.contains(uid)).collect();
    let (id, uid_validity) = (folder.id, folder.uid_validity);
    // shortcut: the sign of the time says whose word it was, so that the store needs no new column. Add one when
    // something else reads the time.
    let time = if alone && silent { -host.now() } else { host.now() };
    let stored = host.with(|store| match alone {
        true => left
            .iter()
            .try_for_each(|&uid| store.add_refused(id, uid_validity, uid, time)),
        false => store.add_lost(id, uid_validity, &left, time),
    });
    stored.err().unwrap_or_else(|| error.into())
}

fn refused<H: Host>(host: &H, folder: &Folder) -> Result<Vec<Refused>, SyncError> {
    host.with(|store| store.refused(folder.id, folder.uid_validity))
}

/// It ends the connection each time, without the server's word about it.
fn stuck(refused: &Refused) -> bool {
    refused.tries >= PATIENT && refused.last < 0
}

fn due(refused: &Refused, now: i64) -> bool {
    let wait = match refused.tries {
        0 | 1 => 0,
        tries => (AGAIN << (tries - 2).min(16)).min(LATEST),
    };
    now >= refused.last.saturating_abs().saturating_add(wait)
}

/// In seconds since 1970 in UTC.
pub(crate) fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs() as i64)
}

fn flags(all: &[String]) -> Flags {
    let has = |name: &str| all.iter().any(|flag| flag.eq_ignore_ascii_case(name));
    Flags {
        seen: has("\\Seen"),
        flagged: has("\\Flagged"),
        answered: has("\\Answered"),
    }
}

/// As the store writes them.
fn role_name(role: Role) -> &'static str {
    match role {
        Role::Inbox => "inbox",
        Role::All => "all",
        Role::Drafts => "drafts",
        Role::Sent => "sent",
        Role::Archive => "archive",
        Role::Spam => "spam",
        Role::Trash => "trash",
    }
}

/// The order of downloading.
fn rank(role: Option<&str>) -> usize {
    // The empty one is for the person's own folders.
    let order = ["inbox", "all", "sent", "drafts", "", "archive", "spam", "trash"];
    let role = role.unwrap_or("");
    order.iter().position(|one| *one == role).unwrap_or(order.len())
}

/// Collects what to tell, so that the app hears of it a few times per second at most. What is left is told when this
/// goes, also after an error.
struct Report<'a, H: Host> {
    host: &'a H,
    lists: bool,
    conversations: BTreeSet<String>,
    done: usize,
    total: usize,
    /// The `done` that was told last.
    told: usize,
    last: Instant,
}

impl<'a, H: Host> Report<'a, H> {
    fn new(host: &'a H) -> Self {
        Report {
            host,
            lists: false,
            conversations: BTreeSet::new(),
            done: 0,
            total: 0,
            told: 0,
            last: Instant::now(),
        }
    }

    fn changed(&mut self, conversations: Vec<String>) {
        self.lists |= !conversations.is_empty();
        self.conversations.extend(conversations);
    }

    fn folders(&mut self, before: &[ServerFolder], after: &[ServerFolder]) {
        let names = |all: &[ServerFolder]| -> Vec<(String, Option<String>)> {
            all.iter().map(|one| (one.path.clone(), one.role.clone())).collect()
        };
        self.lists |= names(before) != names(after);
    }

    fn progress(&mut self) {
        if self.total > 0 {
            self.told = self.done;
            self.host.event(Event::Progress {
                done: self.done,
                total: self.total,
            });
        }
    }

    fn tick(&mut self) {
        if self.last.elapsed() >= BETWEEN_EVENTS {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if self.done != self.told {
            self.progress();
        }
        if self.lists {
            self.lists = false;
            self.host.event(Event::Changed {
                lists: true,
                conversations: std::mem::take(&mut self.conversations).into_iter().collect(),
            });
        }
        self.last = Instant::now();
    }
}

impl<H: Host> Drop for Report<'_, H> {
    fn drop(&mut self) {
        self.flush();
    }
}
