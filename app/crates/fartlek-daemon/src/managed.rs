//! Managed accounts: creating and deleting the user and the home of one (ACC-20 to ACC-25).
//!
//! The account's record says how far it has come, before anything is done. So one that was half
//! created or half deleted is known to be that, and creating or deleting it again looks at what is
//! there and does what is missing (ACC-25, RUN-44). Nothing is undone when a step fails: the record
//! stays, and either command goes on from there.
//!
//! Whose user it is, the operating system knows by the mark (ACC-21). Whose home it is, the record
//! knows by the user's id, which is written down before the home is given away. What is in the home is
//! deleted under that id, as with a runner's directory (RUN-64, RUN-98), and before the user is, so
//! that no other user gets the id while there is still something that belongs to it.
//!
//! Only if the volume with the home is lost for good does the user go and the home stay (STO-26). Then
//! there is no `delete.home`, and nothing here looks at where the home was.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fartlek_core::Secret;
use fartlek_core::account::{
    Account, AccountKind, AccountName, Managed, ManagedState, SearchPath, UserStatus, check_user,
};
use fartlek_core::operation::{Failure, Operation, Plan, Reason, RequestedBy, StepPlan};
use fartlek_core::runner::default_path;
use fartlek_core::storage::if_lost;
use fartlek_platform::{ManagedUser, Platform, User};
use fartlek_store::{AccountAdded, AccountRemoved, Store};
use serde::{Deserialize, Serialize};

use crate::accounts::{control_group, removed, require_own_id, rights, subject};
use crate::adding::is_there;
use crate::given;
use crate::hub::{Hub, KnownAccount};
use crate::operations::{Kinds, Operations, Work};
use crate::problem::Problem;
use crate::programs::{COUNT_ALL, DU, KILL, KILL_ALL};
use crate::runner_files::MOMENT;
use crate::runners::new_mark;
use crate::storage::{Storage, not_prepared};

/// They are stored, so they never change.
const CREATE: &str = "create-account";
const DELETE: &str = "delete-account";
const LEAVE: &str = "delete-account-and-leave-home";

const CREATE_USER: &str = "create.user";
const CREATE_HOME: &str = "create.home";
const DELETE_HOME: &str = "delete.home";
const DELETE_USER: &str = "delete.user";
const DELETE_RECORD: &str = "delete.record";

/// Where a program runs that works on no files. It is on every machine, whatever became of the storage
/// root, and everybody may enter it.
const ANYWHERE: &str = "/";

/// How long counting what is in a home may take. A person waits for it.
const LONGEST_COUNTING: Duration = Duration::from_secs(60);

/// Creates and deletes managed accounts. Clones are the same one.
#[derive(Clone)]
pub struct ManagedAccounts {
    store: Store,
    hub: Hub,
    platform: Platform,
    storage: Storage,
}

/// What would go with an account.
pub struct Deletion {
    pub known: Arc<KnownAccount>,
    pub home: PathBuf,
    /// How many bytes are in its home, if that could be found out.
    pub home_bytes: Option<u64>,
}

impl ManagedAccounts {
    pub fn new(store: Store, hub: Hub, platform: Platform, storage: Storage) -> Self {
        Self {
            store,
            hub,
            platform,
            storage,
        }
    }

    pub fn kinds(&self) -> Kinds {
        let kind = |kind: &'static str, how| {
            let this = self.clone();
            let restore = move |request: &str| {
                let request: Request = serde_json::from_str(request).ok()?;
                let name = AccountName::parse(&request.name).ok()?;
                // It was checked before it was stored.
                let path = request.path.and_then(|path| SearchPath::parse(&path).ok());
                Some(Arc::new(this.work(name, how, path)) as Arc<dyn Work>)
            };
            (kind, Box::new(restore) as _)
        };
        Kinds::from([
            kind(CREATE, How::Create),
            kind(DELETE, How::Delete),
            kind(LEAVE, How::Leave),
        ])
    }

    /// Where the homes are.
    pub fn storage(&self) -> &Storage {
        &self.storage
    }

    /// The `PATH` that runners start with whose account has none of its own (RUN-34). `None` if the
    /// system does not say what it is.
    pub fn default_path(&self) -> Option<&'static str> {
        self.platform.hardware.kind().ok().map(default_path)
    }

    /// Where the home of an account is (ACC-23, STO-3).
    pub fn home(&self, name: &AccountName) -> PathBuf {
        self.storage.root().home(name)
    }

    /// The account as it would be recorded if somebody created it now. One that is there and managed
    /// is as it is, whatever is missing of it.
    pub async fn check_creation(&self, name: &AccountName) -> Result<KnownAccount, Problem> {
        self.storage.check().await?;
        if let Some(known) = self.hub.account(name) {
            // A Linux runner's comes and goes with its runner (LNX-2).
            let runners = self.hub.runners();
            let own = runners
                .iter()
                .find(|runner| runner.identity().linux() && runner.identity().account() == name);
            if let Some(runner) = own {
                return Err(Problem::AccountInUse(vec![runner.name().clone()]));
            }
            return match known.account.managed() {
                Some(_) => Ok(KnownAccount::clone(&known)),
                None => Err(name.taken().into()),
            };
        }
        let account = Account::new_managed(name.clone(), new_mark()?);
        // As long as nothing says that Fartlek made it, it did not (ACC-21).
        if self.user(&account).await?.is_some() {
            return Err(Problem::UserExists(account.user));
        }
        let home = self.home(name);
        if is_there(&home)? {
            return Err(name.home_taken(&home).into());
        }
        let added = self.store.add_account(&account, true).await?;
        refuse(&account, added)?;
        Ok(KnownAccount {
            account,
            status: UserStatus::Unknown,
        })
    }

    /// Starts to create an account, or to finish one. With a `path`, its runners start with that
    /// `PATH` (ACC-30).
    pub async fn create(
        &self,
        operations: &Operations,
        name: AccountName,
        path: Option<SearchPath>,
        requested_by: RequestedBy,
    ) -> Result<u64, Problem> {
        // Until the account is recorded, somebody could choose another storage root.
        let stays = self.storage.stays().await;
        let work = Arc::new(self.work(name.clone(), How::Create, path));
        let this = self.clone();
        // Asked once nothing else can be changing it.
        let save = async move |operation: Operation| {
            let _stays = stays;
            let known = this.check_creation(&name).await?;
            if this.hub.account(&name).is_some() {
                return Ok(this.store.save_operation(&operation).await?);
            }
            let added = this.store.start_adding_account(&known.account, &operation);
            refuse(&known.account, added.await?)?;
            this.hub.put_account(known);
            Ok(())
        };
        operations.start_with(work, None, requested_by, save).await
    }

    /// The account that belongs to a Linux runner, to be made and deleted with it (LNX-2). Its record is
    /// there. `again` is what a person is told to do when something fails.
    pub fn own(&self, name: &AccountName, leave_data: bool, again: String) -> Own {
        let how = if leave_data { How::Leave } else { How::Delete };
        Own(Working {
            again,
            ..self.work(name.clone(), how, None)
        })
    }

    /// Finds out whether an account can be deleted now, and what would go with it (ACC-24). With
    /// `leave_data` its home would not (STO-26).
    pub async fn check_deletion(
        &self,
        operations: &Operations,
        name: &AccountName,
        leave_data: bool,
    ) -> Result<Deletion, Problem> {
        let (known, managed) = self.find(name)?;
        self.check_storage(name, leave_data).await?;
        let free = operations.claims().check_free(&subject(name));
        free.map_err(|taken| Problem::Busy(taken.0))?;
        removed(self.store.remove_account(name, true).await?)?;
        let home = self.home(name);
        let home_bytes = match managed.uid {
            _ if leave_data => None,
            Some(uid) if is_there(&home)? => self.count(&home, uid).await,
            _ => Some(0),
        };
        Ok(Deletion {
            known,
            home,
            home_bytes,
        })
    }

    /// Starts to delete an account. From here on no runner can use it, and nothing leads back.
    pub async fn delete(
        &self,
        operations: &Operations,
        name: AccountName,
        leave_data: bool,
        requested_by: RequestedBy,
    ) -> Result<u64, Problem> {
        let how = if leave_data { How::Leave } else { How::Delete };
        let work = Arc::new(self.work(name.clone(), how, None));
        let this = self.clone();
        // Asked once nothing else can be changing it.
        let save = async move |operation: Operation| {
            let (known, managed) = this.find(&name)?;
            this.check_storage(&name, leave_data).await?;
            let mut known = KnownAccount::clone(&known);
            known.account.kind = AccountKind::Managed(Managed {
                state: ManagedState::Deleting,
                ..managed
            });
            let deleting = this
                .store
                .start_deleting_account(&known.account, &operation);
            removed(deleting.await?)?;
            this.hub.put_account(known);
            Ok(())
        };
        operations.start_with(work, None, requested_by, save).await
    }

    async fn check_storage(&self, name: &AccountName, leave_data: bool) -> Result<(), Problem> {
        let command = command(name);
        let checked = self.storage.check_removal(leave_data, &command, ITS_HOME);
        checked.await
    }

    fn find(&self, name: &AccountName) -> Result<(Arc<KnownAccount>, Managed), Problem> {
        let known = self.hub.account(name);
        let known = known.ok_or(Problem::NoSuchAccount)?;
        match known.account.managed().cloned() {
            Some(managed) => Ok((known, managed)),
            None => Err(Problem::OtherAccountKind {
                why: format!("Fartlek did not create the user `{}`", known.account.user),
                next: format!(
                    "Run `fartlek account rm {name}`, which removes the account and leaves the \
                     user."
                ),
            }),
        }
    }

    /// The operating system's user with the name that this account's has, whoever made it.
    async fn user(&self, account: &Account) -> fartlek_platform::Result<Option<User>> {
        self.platform.accounts.user(account.user.as_str()).await
    }

    /// How many bytes are in a home, counted by its owner. `None` if that cannot be found out.
    async fn count(&self, home: &Path, uid: u32) -> Option<u64> {
        let what = "counting what is in it";
        let count = (DU, &COUNT_ALL[..]);
        let counted = given::run_tool(&self.platform, home, uid, what, count, LONGEST_COUNTING);
        let counted = counted.await.ok()?;
        // It says how much it found also if it could not look at everything, and then fails.
        let text = String::from_utf8(counted.stdout).ok()?;
        let blocks: u64 = text.split_whitespace().next()?.parse().ok()?;
        blocks.checked_mul(1024)
    }

    fn work(&self, name: AccountName, how: How, path: Option<SearchPath>) -> Working {
        let again = match how {
            How::Create => format!(
                "To go on where this stopped, run `fartlek account create {name}` again. To delete \
                 what there is, run `fartlek account rm {name}`."
            ),
            How::Delete | How::Leave => format!(
                "Put that right, then run `{}{}` again. It goes on where this stopped.",
                command(&name),
                if how == How::Leave {
                    " --leave-data"
                } else {
                    ""
                }
            ),
        };
        Working {
            home: self.home(&name),
            managed: self.clone(),
            name,
            how,
            path,
            again,
        }
    }
}

fn refuse(account: &Account, added: AccountAdded) -> Result<(), Problem> {
    match added {
        AccountAdded::Added => Ok(()),
        AccountAdded::NameTaken => Err(account.name.taken().into()),
        AccountAdded::UserTaken(by) => Err(account.user.taken(&by).into()),
    }
}

/// The request, as it is stored with the operation. How far the account has come is in its own
/// record.
#[derive(Serialize, Deserialize)]
struct Request {
    name: String,
    /// The `PATH` that a new account is to have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    Create,
    Delete,
    /// Delete the user and the record, and leave the home where it was.
    Leave,
}

/// What of an account is on the storage root, as a person reads it.
const ITS_HOME: &str = "its home";

/// The command that deletes an account.
fn command(name: &AccountName) -> String {
    format!("fartlek account rm {name}")
}

/// One account being created or deleted.
struct Working {
    managed: ManagedAccounts,
    name: AccountName,
    how: How,
    /// The `PATH` that it is to have, if that was said.
    path: Option<SearchPath>,
    home: PathBuf,
    /// What a person is told to do when a step fails, in whole sentences.
    again: String,
}

impl Working {
    fn failed(&self, why: String) -> Failure {
        Failure {
            reason: Reason::StepFailed,
            why,
            next: self.again.clone(),
        }
    }

    fn gone(&self) -> Failure {
        self.failed("the account's record is gone".to_owned())
    }

    /// What the operating system said goes to the log.
    fn broken(&self, why: &str, error: &dyn std::fmt::Display) -> Failure {
        tracing::error!(account = %self.name, "{error}");
        self.failed(why.to_owned())
    }

    fn account(&self) -> Result<(Account, Managed), Failure> {
        let known = self.managed.hub.account(&self.name);
        let account = known.map(|known| known.account.clone());
        let managed = account.and_then(|account| {
            let managed = account.managed()?.clone();
            Some((account, managed))
        });
        managed.ok_or_else(|| self.gone())
    }

    /// Stores how far the account has come, and announces it. `status` is what is known of its user
    /// now, if that is news.
    async fn change(
        &self,
        state: ManagedState,
        uid: Option<u32>,
        status: Option<UserStatus>,
    ) -> Result<(), Failure> {
        let (mut account, managed) = self.account()?;
        account.kind = AccountKind::Managed(Managed {
            state,
            uid,
            ..managed
        });
        let ManagedAccounts { store, hub, .. } = &self.managed;
        let saved = store.save_account(&account).await;
        let saved = saved.map_err(|error| {
            self.broken(
                "the daemon could not write down how far it has come",
                &error,
            )
        })?;
        if !saved {
            return Err(self.gone());
        }
        let known = hub.account(&self.name);
        let status = status.or(known.map(|known| known.status));
        hub.put_account(KnownAccount {
            account,
            status: status.unwrap_or(UserStatus::Unknown),
        });
        Ok(())
    }

    async fn set_path(&self, path: Option<&SearchPath>) -> Result<(), Failure> {
        let ManagedAccounts { store, hub, .. } = &self.managed;
        let stored = store.set_account_path(&self.name, path).await;
        let why = "the daemon could not change the account's record";
        stored.map_err(|error| self.broken(why, &error))?;
        hub.set_account_path(&self.name, path.cloned());
        Ok(())
    }

    async fn user(&self, account: &Account) -> Result<Option<User>, Failure> {
        let user = self.managed.user(account).await;
        let why = "the operating system did not say who its user is";
        user.map_err(|error| self.broken(why, &error))
    }

    /// `create.user`: makes sure that there is a user, and that it is the account's own.
    async fn create_user(&self) -> Result<(), Failure> {
        let (account, managed) = self.account()?;
        if managed.state == ManagedState::Deleting {
            // What is left is no account that anybody would want. It goes first.
            self.delete_home().await?;
            self.delete_user().await?;
            // The new account is not the one whose runners started with this `PATH` (ACC-30).
            self.set_path(None).await?;
            self.change(ManagedState::Creating, None, Some(UserStatus::Unknown))
                .await?;
        }
        if self.path.is_some() {
            self.set_path(self.path.as_ref()).await?;
        }
        let (_, managed) = self.account()?;
        let wanted = ManagedUser {
            name: account.user.to_string(),
            mark: managed.mark.clone(),
            home: self.home.clone(),
            // One whose user has gone gets a user again to whom its files belong.
            uid: managed.uid,
        };
        let made = self.managed.platform.managed_users.ensure(&wanted).await;
        let user = made.map_err(|error| match error {
            fartlek_platform::Error::UserExists(_) => self.failed(format!(
                "this machine has a user called `{}` that Fartlek did not make",
                account.user
            )),
            error => self.broken(
                &format!(
                    "the operating system did not make the user `{}`",
                    account.user
                ),
                &error,
            ),
        })?;
        if managed.uid.is_some_and(|uid| uid != user.uid) {
            return Err(self.failed(format!(
                "the user `{}` has another id than when it was made, so its home is not its own",
                account.user
            )));
        }
        // Stored first, so that a home never belongs to somebody whom nobody wrote down.
        self.change(managed.state, Some(user.uid), None).await?;
        self.check(&account, &user).await
    }

    /// Makes sure that the user may be an account (ACC-5, ACC-10 to ACC-12). The operating system may
    /// give a new user more rights than it was asked to.
    async fn check(&self, account: &Account, user: &User) -> Result<(), Failure> {
        let users = &*self.managed.platform.accounts;
        let group = control_group(users).await;
        let why = "the operating system did not say what its user may do";
        let group = group.map_err(|error| self.broken(why, &error))?;
        let allowed = check_user(&account.user, rights(user), &group, false);
        allowed.map_err(|refusal| self.failed(refusal.why))?;
        let own = require_own_id(users, &self.managed.hub, &account.user, user.uid).await;
        own.map_err(|problem| match problem {
            Problem::Invalid(invalid) => self.failed(invalid.why),
            _ => self.failed(why.to_owned()),
        })
    }

    /// `create.home`: makes sure that the user has a home that nobody else can look into (ACC-23).
    /// Then the account is ready.
    async fn create_home(&self) -> Result<(), Failure> {
        let (account, managed) = self.account()?;
        let user = self.user(&account).await?;
        let user = user.filter(|user| managed.uid == Some(user.uid));
        let user = user.ok_or_else(|| {
            self.failed(format!("the user `{}` is not there any more", account.user))
        })?;
        let prepared = self.managed.storage.prepare();
        prepared.map_err(|error| not_prepared(error, &self.again))?;
        let given = &self.managed.platform.directories;
        let given = given.give(&self.home, &user).await;
        given.map_err(|error| {
            self.broken(&format!("its home {:?} cannot be used", self.home), &error)
        })?;
        let status = UserStatus::Present(rights(&user));
        self.change(ManagedState::Ready, managed.uid, Some(status))
            .await
    }

    /// `delete.home`: ends whatever still runs as the user, and deletes its home.
    async fn delete_home(&self) -> Result<(), Failure> {
        let (account, managed) = self.account()?;
        // Without an id, it was never given a home.
        let Some(uid) = managed.uid else {
            return Ok(());
        };
        // Without the storage root it would look as if the home were deleted already (STO-22).
        self.require_storage().await?;
        let deleted = self.delete_home_of(&account, uid).await;
        // It may have gone meanwhile. Then nobody knows what is left.
        self.require_storage().await?;
        deleted
    }

    async fn delete_home_of(&self, account: &Account, uid: u32) -> Result<(), Failure> {
        // It would write to the home while that is deleted.
        self.end_programs(account, uid).await?;
        let platform = &self.managed.platform;
        let removed = given::remove_directory(platform, &self.home, Some(uid)).await;
        removed.map_err(|why| self.failed(why))
    }

    /// Ends what jobs left running (RUN-31), which would belong to whoever gets the id next. Only the
    /// user that Fartlek made has anything ended. If somebody else has its id or its name by now, theirs
    /// goes on (ACC-24).
    async fn end_programs(&self, account: &Account, uid: u32) -> Result<(), Failure> {
        let platform = &self.managed.platform;
        let mark = &account.managed().ok_or_else(|| self.gone())?.mark;
        let user = platform.managed_users.find(account.user.as_str(), mark);
        let why = "the operating system did not say who its user is";
        let user = user.await.map_err(|error| self.broken(why, &error))?;
        if user.is_none_or(|user| user.uid != uid) {
            return Ok(());
        }
        let what = "ending what still runs as its user";
        let kill = (KILL, &KILL_ALL[..]);
        // It also fails if there is nothing to end.
        let ended = given::run_tool(platform, Path::new(ANYWHERE), uid, what, kill, MOMENT).await;
        ended.map(drop).map_err(|why| self.failed(why))
    }

    async fn require_storage(&self) -> Result<(), Failure> {
        let there = self.managed.storage.check().await;
        let if_lost = match self.how {
            // The account goes on being made, so nobody wants to be rid of it.
            How::Create => String::new(),
            How::Delete | How::Leave => format!(" {}", if_lost(&command(&self.name), ITS_HOME)),
        };
        let again = format!("{}{if_lost}", self.again);
        there.map_err(|unavailable| unavailable.failure(&again))
    }

    /// `delete.user`: deletes the user, if it is the one that Fartlek made. If its home stays, what it
    /// runs has not been ended yet.
    async fn delete_user(&self) -> Result<(), Failure> {
        let (account, managed) = self.account()?;
        if let (How::Leave, Some(uid)) = (self.how, managed.uid) {
            self.end_programs(&account, uid).await?;
        }
        let (users, user) = (&self.managed.platform.managed_users, &account.user);
        match users.delete(user.as_str(), &managed.mark).await {
            Ok(true) => Ok(()),
            Ok(false) => {
                tracing::warn!(
                    account = %self.name,
                    %user,
                    "A user has the name that the account's had, and Fartlek did not make it. It is \
                     left as it is."
                );
                Ok(())
            }
            Err(error) => {
                let why = format!("the operating system did not delete the user `{user}`");
                Err(self.broken(&why, &error))
            }
        }
    }

    /// `delete.record`: forgets the account.
    async fn forget(&self) -> Result<(), Failure> {
        let ManagedAccounts { store, hub, .. } = &self.managed;
        match store.remove_account(&self.name, false).await {
            Ok(AccountRemoved::Removed | AccountRemoved::NoSuchAccount) => {
                hub.delete_account(&self.name);
                Ok(())
            }
            Ok(AccountRemoved::InUse(_)) => Err(self.failed("a runner uses it".to_owned())),
            Err(error) => {
                let why = "the daemon could not delete the account's record";
                Err(self.broken(why, &error))
            }
        }
    }
}

/// The account of one Linux runner. Each of these can be done again, and goes on where it stopped.
pub struct Own(Working);

impl Own {
    /// Makes sure that it has a user and a home.
    pub async fn create(&self) -> Result<(), Failure> {
        self.0.create_user().await?;
        self.0.create_home().await
    }

    /// Deletes its home and its user.
    pub async fn delete(&self) -> Result<(), Failure> {
        // It may be gone altogether.
        let Ok((_, managed)) = self.0.account() else {
            return Ok(());
        };
        let change = self.0.change(ManagedState::Deleting, managed.uid, None);
        change.await?;
        if self.0.how != How::Leave {
            self.0.delete_home().await?;
        }
        self.0.delete_user().await
    }

    /// Forgets it, once its runner is forgotten.
    pub async fn forget(&self) -> Result<(), Failure> {
        // Once its runner is forgotten, a person can make the account again for something else.
        match self.0.account() {
            Ok((_, managed)) if managed.state == ManagedState::Deleting => self.0.forget().await,
            _ => Ok(()),
        }
    }
}

#[tonic::async_trait]
impl Work for Working {
    fn plan(&self) -> Plan {
        let step = |name, title: String| StepPlan {
            name,
            title,
            needs_secret: false,
            // The next command goes on from there, whichever it is (ACC-25).
            can_undo: false,
            settles: false,
        };
        let user = self.name.managed_user();
        let (kind, verb, steps) = match self.how {
            How::Create => (
                CREATE,
                "create",
                vec![
                    step(CREATE_USER, format!("Create the user {user}")),
                    step(CREATE_HOME, "Make its home".to_owned()),
                ],
            ),
            How::Delete => (
                DELETE,
                "delete",
                vec![
                    step(DELETE_HOME, "Delete its home".to_owned()),
                    step(DELETE_USER, format!("Delete the user {user}")),
                    step(DELETE_RECORD, "Forget it".to_owned()),
                ],
            ),
            How::Leave => (
                LEAVE,
                "delete",
                vec![
                    step(DELETE_USER, format!("Delete the user {user}")),
                    step(DELETE_RECORD, "Forget it".to_owned()),
                ],
            ),
        };
        let request = Request {
            name: self.name.to_string(),
            path: self.path.as_ref().map(ToString::to_string),
        };
        Plan {
            kind,
            // It holds only text, which always becomes JSON.
            request: serde_json::to_string(&request).unwrap_or_default(),
            what: format!("{verb} the account {}", self.name),
            subject: subject(&self.name),
            steps,
        }
    }

    async fn run(&self, step: &str, _secret: Option<&Secret>) -> Result<(), Failure> {
        match step {
            CREATE_USER => self.create_user().await,
            CREATE_HOME => {
                let made = self.create_home().await;
                match (made, self.managed.storage.check().await) {
                    (Err(failure), Err(gone)) => Err(gone.explains(failure, &self.again)),
                    (made, _) => made,
                }
            }
            DELETE_HOME => self.delete_home().await,
            DELETE_USER => self.delete_user().await,
            DELETE_RECORD => self.forget().await,
            step => Err(self.failed(format!("there is no step {step}"))),
        }
    }

    async fn undo(&self, _step: &str, _because: &Failure) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
