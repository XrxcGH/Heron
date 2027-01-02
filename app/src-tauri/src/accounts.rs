//! What the account screens ask for: finding servers, signing in, and the list of accounts. A call that fails says only that it failed,
//! because a reason could hold what was sent.

use crate::{
    frame::open_in_browser,
    mail::{self, Problem},
    storage::Storage,
    sync,
};
use heron_net::{
    setup::{self, CheckError, Found, Servers, Side},
    signin::{self, ClientFile, SignInError, Tokens},
};
use heron_store::{KeyError, KeyStore, MailError, Secret};
use serde::{Deserialize, Serialize};
use std::{
    mem,
    sync::{Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};
use tauri::{async_runtime::spawn_blocking, ipc::Channel, AppHandle, Manager, State};
use tokio::{select, sync::oneshot};
use zeroize::Zeroizing;

/// What Windows calls the client file of the person.
const CLIENT: &str = "Google client";
/// How many messages go in one step, so that the rest of Heron can use the database in between.
const STEP: usize = 500;

/// The names that the servers expect, and the password for both.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasswordSignIn {
    servers: Servers,
    reading: String,
    sending: String,
    password: Zeroizing<String>,
    /// Whether it is one that the provider makes for one app, so that the page can ask for it by that name.
    app_password: bool,
}

#[derive(Deserialize)]
#[serde(tag = "with", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum NewAccount {
    Password {
        name: String,
        address: String,
        sign_in: PasswordSignIn,
    },
    Google {
        name: String,
        address: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    name: String,
    sign_in: Option<PasswordSignIn>,
    #[serde(default)]
    google: bool,
}

/// How an account signs in. The database holds it in this form too, so it never has a password.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "signIn", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Details {
    Password {
        servers: Servers,
        reading: String,
        sending: String,
        app_password: bool,
    },
    Google,
    None,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    id: String,
    name: String,
    address: String,
    kind: String,
    /// The person removed it, but Heron did not finish that.
    removing: bool,
    /// Milliseconds since 1970.
    last_sync: Option<i64>,
    problem: Option<Problem>,
}

#[derive(Serialize)]
pub struct Refused {
    side: Side,
    error: CheckError,
}

/// The sign-in with Google that is going on, and what the last one gave.
#[derive(Default)]
pub struct SigningIn {
    stop: Mutex<Option<oneshot::Sender<()>>>,
    /// Until the account is stored, with the address that the person signed in for.
    given: Mutex<Option<(String, Tokens)>>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SigningIn {
    /// The tokens for this address, once.
    fn take(&self, address: &str) -> Result<Secret, ()> {
        match lock(&self.given).take() {
            Some((given, tokens)) if given == address => Ok(Secret::new(tokens.refresh.as_bytes().to_vec())),
            _ => Err(()),
        }
    }
}

/// Gmail gives each message and conversation an id of its own, also to someone who uses an app password.
fn kind(servers: &Servers) -> &'static str {
    match servers.imap.host.to_ascii_lowercase().as_str() {
        "imap.gmail.com" | "imap.googlemail.com" => "gmail",
        _ => "imap",
    }
}

fn json(details: &Details) -> Result<String, ()> {
    serde_json::to_string(details).map_err(drop)
}

/// The kind of the account, how it signs in, and its secret.
fn taken_apart(sign_in: PasswordSignIn) -> Result<(&'static str, String, Secret), ()> {
    let PasswordSignIn {
        servers,
        reading,
        sending,
        password,
        app_password,
    } = sign_in;
    let secret = Secret::new(password.as_bytes().to_vec());
    let kind = kind(&servers);
    let details = Details::Password {
        servers,
        reading,
        sending,
        app_password,
    };
    Ok((kind, json(&details)?, secret))
}

fn list(storage: &Storage) -> Result<Vec<Listed>, ()> {
    let accounts = storage.with(|store, _| store.accounts())?;
    let listed = accounts.into_iter().map(|account| Listed {
        id: account.uid,
        name: account.name,
        address: account.address,
        kind: account.kind,
        removing: account.removing,
        last_sync: account.last_sync.map(mail::millis),
        problem: account.problem.as_deref().map(Problem::read),
    });
    Ok(listed.collect())
}

fn details(storage: &Storage, id: &str) -> Result<Details, ()> {
    let accounts = storage.with(|store, _| store.accounts())?;
    let account = accounts.into_iter().find(|account| account.uid == id).ok_or(())?;
    serde_json::from_str(&account.servers).map_err(drop)
}

/// False when there is already an account with this address.
fn add(storage: &Storage, signing: &SigningIn, account: NewAccount) -> Result<bool, ()> {
    let (name, address, (kind, servers, secret)) = match account {
        NewAccount::Password { name, address, sign_in } => (name, address, taken_apart(sign_in)?),
        NewAccount::Google { name, address } => {
            let secret = signing.take(&address)?;
            (name, address, ("gmail", json(&Details::Google)?, secret))
        }
    };
    storage.with(
        |store, keys| match store.add_account(&name, &address, kind, &servers, keys, &secret) {
            Err(MailError::Taken) => Ok(false),
            added => added.map(|()| true),
        },
    )
}

fn edit(storage: &Storage, signing: &SigningIn, id: &str, change: Change) -> Result<(), ()> {
    let Change { name, sign_in, google } = change;
    if sign_in.is_none() && !google {
        return storage.with(|store, _| store.rename_account(id, &name));
    }
    let accounts = storage.with(|store, _| store.accounts())?;
    let account = accounts.iter().find(|account| account.uid == id).ok_or(())?;
    let (kind, servers, secret) = match sign_in {
        Some(sign_in) => taken_apart(sign_in)?,
        None => ("gmail", json(&Details::Google)?, signing.take(&account.address)?),
    };
    // Where the mail is read: the IMAP server, and the name there. Message numbers count only for both.
    let mailbox = |servers: &str| match serde_json::from_str(servers) {
        Ok(Details::Password { servers, reading, .. }) => Some((servers.imap.host.to_ascii_lowercase(), reading)),
        Ok(Details::Google) => Some(("imap.gmail.com".into(), account.address.clone())),
        _ => None,
    };
    let moved = mailbox(&account.servers) != mailbox(&servers);
    storage.with(|store, keys| store.change_account(id, &name, kind, &servers, moved, keys, &secret))
}

/// If Heron stops halfway, the account is still there with what is left of its mail, and can be removed again.
fn remove(storage: &Storage, id: &str, mut tell: impl FnMut(usize, usize)) -> Result<(), ()> {
    let total = storage.with(|store, _| {
        store.begin_removing(id)?;
        store.count_messages(id)
    })?;
    let mut done = 0;
    loop {
        let removed = storage.with(|store, _| store.remove_messages(id, STEP))?;
        if removed == 0 {
            break;
        }
        done += removed;
        tell(done, total.max(done));
        // So that something else that waits for the database gets its turn.
        thread::sleep(Duration::from_millis(1));
    }
    storage.with(|store, keys| store.remove_account(id, keys))
}

/// `None` also when what Windows has is not a client file, so that the person can choose it again.
pub(crate) fn client(keys: &dyn KeyStore) -> Result<Option<ClientFile>, KeyError> {
    let stored = keys.get(CLIENT)?;
    Ok(stored.and_then(|stored| ClientFile::read(std::str::from_utf8(stored.bytes()).ok()?).ok()))
}

fn read_client(storage: &Storage, text: &str) -> Result<Option<SignInError>, ()> {
    let client = match ClientFile::read(text) {
        Ok(client) => client,
        Err(error) => return Ok(Some(error)),
    };
    let secret = Secret::new(client.text().as_bytes().to_vec());
    storage.with(|_, keys| Ok(keys.set(CLIENT, &secret)?))?;
    Ok(None)
}

/// The database and Windows can take a while, so they work away from the window.
async fn away<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&Storage, &SigningIn) -> Result<T, ()> + Send + 'static,
) -> Result<T, ()> {
    spawn_blocking(move || work(&app.state::<Storage>(), &app.state::<SigningIn>()))
        .await
        .map_err(drop)?
}

#[tauri::command]
pub async fn list_accounts(app: AppHandle) -> Result<Vec<Listed>, ()> {
    away(app, |storage, _| list(storage)).await
}

#[tauri::command]
pub async fn account_details(app: AppHandle, id: String) -> Result<Details, ()> {
    away(app, move |storage, _| details(storage, &id)).await
}

#[tauri::command]
pub async fn find_servers(address: String) -> Vec<Found> {
    setup::find_servers(&address).await
}

/// `None` when both servers accept the sign-in.
#[tauri::command]
pub async fn check_sign_in(sign_in: PasswordSignIn) -> Option<Refused> {
    let PasswordSignIn {
        servers,
        reading,
        sending,
        password,
        ..
    } = sign_in;
    let checked = setup::check(&servers, &reading, &sending, &password).await;
    checked.err().map(|(side, error)| Refused { side, error })
}

#[tauri::command]
pub async fn has_google_client(app: AppHandle) -> Result<bool, ()> {
    away(app, |storage, _| storage.with(|_, keys| Ok(client(keys)?.is_some()))).await
}

#[tauri::command]
pub async fn read_google_client(app: AppHandle, text: String) -> Result<Option<SignInError>, ()> {
    let text = Zeroizing::new(text);
    away(app, move |storage, _| read_client(storage, &text)).await
}

#[tauri::command]
pub async fn google_sign_in(
    app: AppHandle,
    signing: State<'_, SigningIn>,
    address: String,
) -> Result<Option<SignInError>, ()> {
    let (stop, stopped) = oneshot::channel();
    // One that still waits ends here, because its `stop` goes away.
    *lock(&signing.stop) = Some(stop);
    *lock(&signing.given) = None;
    let Some(client) = away(app, |storage, _| storage.with(|_, keys| Ok(client(keys)?))).await? else {
        return Ok(Some(SignInError::ClientFile));
    };
    // Nothing is kept unless Gmail takes the token for this address.
    let signed = async {
        let tokens = signin::google_sign_in(&client, &address, open_in_browser).await?;
        signin::google_check_address(&address, &tokens.access).await?;
        Ok::<_, SignInError>(tokens)
    };
    let answer = select! {
        answer = signed => answer,
        _ = stopped => return Err(()),
    };
    Ok(match answer {
        Ok(tokens) => {
            *lock(&signing.given) = Some((address, tokens));
            None
        }
        Err(error) => Some(error),
    })
}

/// The person no longer waits for the browser.
#[tauri::command]
pub fn stop_google_sign_in(signing: State<SigningIn>) {
    *lock(&signing.stop) = None;
}

#[tauri::command]
pub async fn add_account(app: AppHandle, account: NewAccount) -> Result<bool, ()> {
    let added = away(app.clone(), move |storage, signing| add(storage, signing, account)).await;
    sync::start(&app);
    mail::changed(&app, true, vec![]);
    added
}

#[tauri::command]
pub async fn edit_account(app: AppHandle, id: String, change: Change) -> Result<(), ()> {
    let tasks = app.clone();
    let edited = away(app.clone(), move |storage, signing| {
        if change.sign_in.is_none() && !change.google {
            return edit(storage, signing, &id, change);
        }
        // Its task ends first, because it could still store what the old server says.
        let mut edited = Err(());
        let tasks = tasks.state::<sync::Tasks>();
        tasks.remove_after(&id, || edited = edit(storage, signing, &id, change));
        edited
    })
    .await;
    sync::start(&app);
    mail::changed(&app, true, vec![]);
    edited
}

#[tauri::command]
pub async fn remove_account(app: AppHandle, id: String, progress: Channel<(usize, usize)>) -> Result<(), ()> {
    let page = app.clone();
    let removed = away(app.clone(), move |storage, _| {
        // Its task ends first, so that no new mail arrives while the old goes.
        page.state::<sync::Tasks>().remove_after(&id, || {
            let _ = storage.with(|store, _| store.begin_removing(&id));
        });
        let mut told = false;
        remove(storage, &id, |done, total| {
            // The account is out of the mail from the first step on, also while the rest of it takes a while.
            if !mem::replace(&mut told, true) {
                mail::changed(&page, true, vec![]);
            }
            let _ = progress.send((done, total));
        })
    })
    .await;
    // One that could not be removed at all syncs again.
    sync::start(&app);
    // Also after an error, because the account shows nowhere once its removal began.
    mail::changed(&app, true, vec![]);
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Stored;
    use heron_store::MemoryKeys;
    use serde_json::{from_value, json, to_value, Value};

    fn storage() -> (tempfile::TempDir, Storage) {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::new(dir.path().to_path_buf(), Ok(Box::new(MemoryKeys::default())));
        assert_eq!(storage.open(), Stored::Ready);
        (dir, storage)
    }

    fn servers(imap: &str) -> Value {
        json!({
            "imap": { "host": imap, "port": 993, "security": "tls", "login": "address" },
            "smtp": { "host": "smtp.example.com", "port": 587, "security": "startTls", "login": "other" },
        })
    }

    /// As the page sends it.
    fn sign_in(imap: &str, password: &str) -> Value {
        json!({ "servers": servers(imap), "reading": "ana@example.com", "sending": "ana", "password": password, "appPassword": true })
    }

    fn new(address: &str, imap: &str) -> NewAccount {
        from_value(
            json!({ "name": "Studio", "address": address, "with": "password", "signIn": sign_in(imap, "made-up") }),
        )
        .unwrap()
    }

    fn change(change: Value) -> Change {
        from_value(change).unwrap()
    }

    fn secret(storage: &Storage, id: &str) -> Option<Vec<u8>> {
        let accounts = storage.with(|store, _| store.accounts()).unwrap();
        let name = accounts.into_iter().find(|account| account.uid == id)?.sign_in.unwrap();
        let found = storage.with(|_, keys| Ok(keys.get(&name)?)).unwrap();
        found.map(|secret| secret.bytes().to_vec())
    }

    fn signed_in(address: &str, refresh: &str) -> SigningIn {
        let tokens = Tokens {
            access: Zeroizing::new("short".into()),
            lasts: Duration::from_secs(10),
            refresh: Zeroizing::new(refresh.into()),
        };
        SigningIn {
            given: Mutex::new(Some((address.into(), tokens))),
            ..SigningIn::default()
        }
    }

    #[test]
    fn an_account_with_a_password_is_added_changed_and_removed() {
        let (_dir, storage) = storage();
        let nobody = SigningIn::default();
        add(&storage, &nobody, new("ana@example.com", "imap.example.com")).unwrap();
        assert_eq!(
            add(&storage, &nobody, new("sam@example.com", "IMAP.gmail.com")),
            Ok(true)
        );
        assert_eq!(
            add(&storage, &nobody, new("Sam@example.com", "imap.example.com")),
            Ok(false)
        );
        let listed = list(&storage).unwrap();
        let (id, other) = (listed[0].id.as_str(), listed[1].id.as_str());
        let shown = json!({ "id": id, "name": "Studio", "address": "ana@example.com", "kind": "imap", "removing": false, "lastSync": null, "problem": null });
        assert_eq!(to_value(&listed[0]).unwrap(), shown);
        assert_eq!(listed[1].kind, "gmail");
        let how = |imap| json!({ "signIn": "password", "servers": servers(imap), "reading": "ana@example.com", "sending": "ana", "appPassword": true });
        assert_eq!(
            to_value(details(&storage, id).unwrap()).unwrap(),
            how("imap.example.com")
        );
        assert_eq!(secret(&storage, id).unwrap(), b"made-up");

        edit(&storage, &nobody, id, change(json!({ "name": "Work" }))).unwrap();
        assert_eq!(
            to_value(details(&storage, id).unwrap()).unwrap(),
            how("imap.example.com")
        );
        assert_eq!(secret(&storage, id).unwrap(), b"made-up");
        let next = change(json!({ "name": "Work", "signIn": sign_in("mail.example.com", "newer") }));
        edit(&storage, &nobody, id, next).unwrap();
        assert_eq!(list(&storage).unwrap()[0].name, "Work");
        assert_eq!(
            to_value(details(&storage, id).unwrap()).unwrap(),
            how("mail.example.com")
        );
        assert_eq!(secret(&storage, id).unwrap(), b"newer");

        remove(&storage, id, |_, _| panic!("there was no mail")).unwrap();
        assert_eq!((secret(&storage, id), details(&storage, id)), (None, Err(())));
        assert_eq!(list(&storage).unwrap(), listed[1..]);
        assert_eq!(secret(&storage, other).unwrap(), b"made-up");
        assert_eq!(remove(&storage, id, |_, _| {}), Err(()));
    }

    #[test]
    fn only_another_place_to_read_from_takes_the_numbers_out_of_use() {
        let (_dir, storage) = storage();
        let nobody = SigningIn::default();
        add(&storage, &nobody, new("ana@example.com", "imap.example.com")).unwrap();
        let id = list(&storage).unwrap().remove(0).id;
        let numbered = || {
            let found = storage.with(|store, _| {
                let account = store.accounts()?.remove(0).id;
                store.set_folders(account, &[("INBOX", Some("inbox"))])?;
                let folder = store.folders(account)?.remove(0);
                let before = folder.uid_validity;
                store.set_uid_validity(folder.id, 7)?;
                Ok(before)
            });
            found.unwrap()
        };
        assert_eq!(numbered(), None);
        let mut sent = sign_in("IMAP.example.com", "newer");
        sent["servers"]["imap"]["port"] = json!(143);
        sent["servers"]["smtp"]["host"] = json!("other.example.com");
        edit(
            &storage,
            &nobody,
            &id,
            change(json!({ "name": "Work", "signIn": sent })),
        )
        .unwrap();
        assert_eq!(numbered(), Some(7));
        let next = change(json!({ "name": "Work", "signIn": sign_in("mail.example.com", "newer") }));
        edit(&storage, &nobody, &id, next).unwrap();
        assert_eq!(numbered(), None);
        let mut sent = sign_in("mail.example.com", "newer");
        sent["reading"] = json!("sam@example.com");
        edit(
            &storage,
            &nobody,
            &id,
            change(json!({ "name": "Work", "signIn": sent })),
        )
        .unwrap();
        assert_eq!(numbered(), None);
    }

    #[test]
    fn a_google_account_needs_the_tokens_of_its_own_address() {
        let (_dir, storage) = storage();
        let account = || from_value(json!({ "name": "Home", "address": "ana@example.com", "with": "google" })).unwrap();
        assert_eq!(add(&storage, &SigningIn::default(), account()), Err(()));
        assert_eq!(add(&storage, &signed_in("sam@example.com", "one"), account()), Err(()));
        assert_eq!(list(&storage).unwrap(), []);
        let signing = signed_in("ana@example.com", "one");
        add(&storage, &signing, account()).unwrap();
        assert_eq!(
            add(&storage, &signing, account()),
            Err(()),
            "the tokens were used twice"
        );
        let id = list(&storage).unwrap().remove(0).id;
        let id = id.as_str();
        assert_eq!(
            to_value(details(&storage, id).unwrap()).unwrap(),
            json!({ "signIn": "google" })
        );
        assert_eq!(secret(&storage, id).unwrap(), b"one");
        let again = || change(json!({ "name": "Home", "google": true }));
        assert_eq!(edit(&storage, &SigningIn::default(), id, again()), Err(()));
        edit(&storage, &signed_in("ana@example.com", "two"), id, again()).unwrap();
        assert_eq!(secret(&storage, id).unwrap(), b"two");
    }

    #[test]
    fn the_client_file_is_kept_without_its_addresses() {
        let (_dir, storage) = storage();
        assert_eq!(read_client(&storage, "{}"), Ok(Some(SignInError::ClientFile)));
        let has = || storage.with(|_, keys| Ok(client(keys)?.is_some()));
        assert_eq!(has(), Ok(false));
        let file = r#"{"installed":{"client_id":"a.apps.googleusercontent.com","client_secret":"made-up","token_uri":"https://bad.example.net/"}}"#;
        assert_eq!(read_client(&storage, file), Ok(None));
        assert_eq!(has(), Ok(true));
        let stored = storage.with(|_, keys| Ok(keys.get(CLIENT)?)).unwrap().unwrap();
        assert!(!String::from_utf8_lossy(stored.bytes()).contains("bad.example.net"));
    }

    #[test]
    fn nothing_works_before_the_mail_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::new(dir.path().to_path_buf(), Ok(Box::new(MemoryKeys::default())));
        assert_eq!(list(&storage), Err(()));
        let added = add(
            &storage,
            &SigningIn::default(),
            new("ana@example.com", "imap.example.com"),
        );
        assert_eq!(added, Err(()));
    }

    #[test]
    fn answers_have_the_words_that_the_page_knows() {
        let found = Found {
            imap: None,
            smtp: None,
            sign_in: setup::SignIn::AppPassword,
            source: setup::Source::Dns,
            confirm: true,
        };
        let words = json!({ "imap": null, "smtp": null, "signIn": "appPassword", "source": "dns", "confirm": true });
        assert_eq!(to_value(found).unwrap(), words);
        let refused = Refused {
            side: Side::Sending,
            error: CheckError::OldEncryption,
        };
        assert_eq!(
            to_value(refused).unwrap(),
            json!({ "side": "sending", "error": "oldEncryption" })
        );
        assert_eq!(to_value(SignInError::NoReturn).unwrap(), "noReturn");
    }
}
