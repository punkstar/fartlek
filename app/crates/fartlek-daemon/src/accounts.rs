//! `fartlek.accounts.v1`: the users that runners run their jobs as.
//!
//! Nothing here can change a user. It is given the platform's `Accounts`, which only reads
//! (ACC-2). The users that Fartlek makes itself are in `managed.rs`.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use fartlek_api::accounts::v1 as api;
use fartlek_api::accounts::v1::accounts_service_server::AccountsService;
use fartlek_core::Invalid;
use fartlek_core::account::{
    Account, AccountKind, AccountName, ControlGroup, ManagedState, Refusal, Rights, SearchPath,
    UserName, UserStatus, check_user, same_user,
};
use fartlek_core::operation::{Failure, Reason, RequestedBy, Subject, SubjectKind};
use fartlek_core::runner::{Runner, RunnerName};
use fartlek_platform::User;
use fartlek_store::{AccountAdded, AccountRemoved, Store};
use tokio::sync::Mutex;
use tokio::time::timeout;
use tonic::{Request, Response, Status};

use crate::api::requested_by;
use crate::hub::{Hub, KnownAccount};
use crate::managed::{Deletion, ManagedAccounts};
use crate::operations::{Claim, Claims, Operations, Taken};
use crate::problem::{Problem, user_gone};
use crate::runners::Runners;

/// How often the daemon looks whether the users are still there.
const LOOK_EVERY: Duration = Duration::from_secs(30);

/// How long whoever adopts a user waits to hear where its home is.
const PATIENCE: Duration = Duration::from_secs(5);

/// Every account of this daemon. Clones are the same ones.
#[derive(Clone)]
pub struct Accounts {
    users: Arc<dyn fartlek_platform::Accounts>,
    store: Store,
    hub: Hub,
    claims: Claims,
    /// Held while a user is being adopted, so that two names for one user are not adopted at the same
    /// moment (ACC-5).
    adopting: Arc<Mutex<()>>,
}

/// A user that is to become an account.
pub struct Adoption {
    pub name: AccountName,
    pub user: UserName,
    pub allow_administrator: bool,
    /// The `PATH` that its runners start with. `None` is the default one (ACC-30).
    pub path: Option<SearchPath>,
    /// Check everything, and change nothing.
    pub dry_run: bool,
}

impl Accounts {
    pub fn new(
        users: Arc<dyn fartlek_platform::Accounts>,
        store: Store,
        operations: &Operations,
    ) -> Self {
        Self {
            users,
            store,
            hub: operations.hub().clone(),
            claims: operations.claims().clone(),
            adopting: Arc::default(),
        }
    }

    /// The operating system's users.
    pub fn users(&self) -> Arc<dyn fartlek_platform::Accounts> {
        self.users.clone()
    }

    /// Records an existing user as an account, if it may be one (ACC-26).
    pub async fn adopt(&self, adoption: Adoption) -> Result<KnownAccount, Problem> {
        let Adoption {
            name,
            user,
            allow_administrator,
            path,
            dry_run,
        } = adoption;
        let _claim = self.claim(&name)?;
        let _adopting = self.adopting.lock().await;
        let found = self.users.user(user.as_str()).await?;
        let found = found.ok_or_else(|| Problem::NoSuchUser(user.clone()))?;
        let group = control_group(&*self.users).await?;
        let rights = rights(&found);
        check_user(&user, rights, &group, allow_administrator).map_err(Problem::Refused)?;

        let account = Account {
            name,
            kind: AccountKind::Existing,
            user,
            path,
        };
        // Names first, because what is wrong with them is easier to see.
        self.add(&account, true).await?;
        require_own_id(&*self.users, &self.hub, &account.user, found.uid).await?;
        if !dry_run {
            self.add(&account, false).await?;
        }
        let known = KnownAccount {
            account,
            status: UserStatus::Present(rights),
        };
        if !dry_run {
            self.hub.put_account(known.clone());
        }
        Ok(known)
    }

    async fn add(&self, account: &Account, dry_run: bool) -> Result<(), Problem> {
        match self.store.add_account(account, dry_run).await? {
            AccountAdded::Added => Ok(()),
            AccountAdded::NameTaken => Err(account.name.taken().into()),
            AccountAdded::UserTaken(by) => Err(account.user.taken(&by).into()),
        }
    }

    /// Removes the record of an account that no runner uses (ACC-14, ACC-27). Returns whether
    /// that is done and not only checked.
    async fn remove(&self, name: &str, dry_run: bool) -> Result<bool, Problem> {
        let name = existing_name(name)?;
        let _claim = self.claim(&name)?;
        // Its user would stay behind, and nobody would know any more that Fartlek made it.
        let known = self.hub.account(&name);
        if known.is_some_and(|known| known.account.managed().is_some()) {
            return Err(Problem::OtherAccountKind {
                why: "Fartlek made its user, which has to be deleted with it".to_owned(),
                next: format!(
                    "Bring this program up to date, then run `fartlek account rm {name}` again."
                ),
            });
        }
        removed(self.store.remove_account(&name, dry_run).await?)?;
        if !dry_run {
            self.hub.delete_account(&name);
        }
        Ok(!dry_run)
    }

    /// Sets the `PATH` that an account's runners start with, from their next start on (ACC-30). `None`
    /// is the default one.
    pub async fn set_path(
        &self,
        name: &AccountName,
        path: Option<SearchPath>,
    ) -> Result<KnownAccount, Problem> {
        let _claim = self.claim(name)?;
        if !self.store.set_account_path(name, path.as_ref()).await? {
            return Err(Problem::NoSuchAccount);
        }
        let known = self.hub.set_account_path(name, path);
        known.ok_or(Problem::NoSuchAccount)
    }

    /// Whether [`set_path`](Self::set_path) would work now. Returns the account as it is.
    fn check_path(&self, name: &AccountName) -> Result<Arc<KnownAccount>, Problem> {
        let free = self.claims.check_free(&subject(name));
        free.map_err(|Taken(holder)| Problem::Busy(holder))?;
        self.hub.account(name).ok_or(Problem::NoSuchAccount)
    }

    /// Lets nothing else change an account meanwhile, or says that something does (DMN-41).
    fn claim(&self, name: &AccountName) -> Result<Claim, Problem> {
        let claim = self.claims.take(&subject(name), None);
        claim.map_err(|Taken(holder)| Problem::Busy(holder))
    }

    /// Goes on looking after the users for as long as the daemon runs.
    pub fn keep_looking(&self, operations: &Operations) {
        let this = self.clone();
        operations.every(LOOK_EVERY, move || {
            let this = this.clone();
            async move { this.look().await }
        });
    }

    /// Looks at every account's user, and blocks or frees the runners of one that has gone or
    /// is back (ACC-13).
    pub async fn look(&self) {
        for known in self.hub.accounts() {
            let Account { name, user, .. } = &known.account;
            // Whoever is creating or deleting it knows more about its user.
            if known.account.check_ready().is_err() {
                continue;
            }
            let status = match self.users.user(user.as_str()).await {
                Ok(Some(found)) => UserStatus::Present(rights(&found)),
                Ok(None) => UserStatus::Missing,
                Err(error) => {
                    // Said once, and not at every look.
                    if known.status != UserStatus::Unknown {
                        tracing::error!(account = %name, "{error}");
                    }
                    UserStatus::Unknown
                }
            };
            if !self.hub.update_account(&known.account, status) {
                continue;
            }
            match status {
                UserStatus::Missing => {
                    tracing::warn!(account = %name, %user, "An account's user does not exist.");
                }
                _ => tracing::info!(account = %name, %user, ?status, "Looked at an account."),
            }
        }
        for runner in self.hub.runners() {
            if let Err(error) = self.notice_user_of(runner.name()).await {
                tracing::error!(runner = %runner.name(), "{error} Trying again.");
            }
        }
    }

    async fn notice_user_of(&self, name: &RunnerName) -> Result<(), fartlek_store::Error> {
        // Takes in whether the runner's user is there, and returns whether that is news.
        let notice = |runner: &mut Runner| {
            let account = self.hub.account(runner.identity().account());
            let exists = match account.map(|known| known.status) {
                None | Some(UserStatus::Unknown) => return false,
                Some(UserStatus::Missing) => false,
                Some(UserStatus::Present(_)) => true,
            };
            runner.notice_user(exists, SystemTime::now())
        };
        let Some(runner) = self.hub.runner(name.as_str()) else {
            return Ok(());
        };
        if !notice(&mut Runner::clone(&runner)) {
            return Ok(());
        }
        // This counts as an operation on the runner (RUN-45). If there is another, the next
        // look comes back to it.
        let subject = Subject {
            kind: SubjectKind::Runner,
            name: name.to_string(),
        };
        let Ok(_claim) = self.claims.take(&subject, None) else {
            return Ok(());
        };
        // It may have changed before the claim was taken.
        let mut news = None;
        let change = |runner: &mut Runner| {
            if notice(runner) {
                news = Some(runner.state().name());
            }
        };
        let runners = Runners::new(self.store.clone(), self.hub.clone());
        runners.change(name, change).await?;
        if let Some(state) = news {
            tracing::info!(runner = %name, state, "Its account's user went or came back.");
        }
        Ok(())
    }
}

/// Looks up the user that an account's programs run as. To be asked right before anything runs,
/// because what the user may do can have changed since it was adopted. Then root and whoever
/// controls the daemon are refused again (ACC-10, ACC-12). An administrator is not: whoever
/// adopted one may have allowed that, and is warned at every list.
pub async fn usable_user(
    users: &dyn fartlek_platform::Accounts,
    hub: &Hub,
    name: &AccountName,
) -> Result<User, Unusable> {
    let known = hub.account(name).ok_or(Unusable::NoSuchAccount)?;
    let ready = known.account.check_ready();
    ready.map_err(|(why, next)| Unusable::NotReady { why, next })?;
    let user = &known.account.user;
    let found = users.user(user.as_str()).await?;
    let found = found.ok_or_else(|| Unusable::UserGone(user.clone()))?;
    let group = control_group(users).await?;
    check_user(user, rights(&found), &group, true).map_err(Unusable::Refused)?;
    Ok(found)
}

/// Why nothing can run as an account now.
#[derive(Debug)]
pub enum Unusable {
    NoSuchAccount,
    /// The account is half created or half deleted.
    NotReady {
        why: String,
        next: String,
    },
    /// The account is there, and its user is not.
    UserGone(UserName),
    Refused(Refusal),
    Platform(fartlek_platform::Error),
}

impl Unusable {
    /// What an operation on this runner fails with. `again` says how to try it again.
    pub fn failure(self, runner: &RunnerName, again: &str) -> Failure {
        let (why, next) = match self {
            Self::UserGone(user) => user_gone(&user),
            Self::Refused(refusal) => (refusal.why, refusal.next),
            Self::NotReady { why, next } => (why, next),
            Self::NoSuchAccount => ("its account is gone".to_owned(), again.to_owned()),
            Self::Platform(error) => {
                tracing::error!(%runner, "{error}");
                let why = "the operating system did not say who its account's user is";
                (why.to_owned(), again.to_owned())
            }
        };
        let reason = Reason::StepFailed;
        Failure { reason, why, next }
    }
}

impl From<fartlek_platform::Error> for Unusable {
    fn from(error: fartlek_platform::Error) -> Self {
        Self::Platform(error)
    }
}

/// Makes sure that no account stands for this user id under another name (ACC-5). The operating system
/// is asked anew, because a user that was deleted and made again has another id. A user that is gone
/// has none.
pub async fn require_own_id(
    users: &dyn fartlek_platform::Accounts,
    hub: &Hub,
    user: &UserName,
    uid: u32,
) -> Result<(), Problem> {
    for known in hub.accounts() {
        // By this name it is the same user.
        if known.account.user == *user {
            continue;
        }
        let other = users.user(known.account.user.as_str()).await?;
        if other.is_some_and(|other| other.uid == uid) {
            return Err(same_user(user, &known.account).into());
        }
    }
    Ok(())
}

/// Says why an account stays (ACC-14).
pub fn removed(removed: AccountRemoved) -> Result<(), Problem> {
    match removed {
        AccountRemoved::Removed => Ok(()),
        AccountRemoved::NoSuchAccount => Err(Problem::NoSuchAccount),
        AccountRemoved::InUse(runners) => Err(Problem::AccountInUse(runners)),
    }
}

/// What an operation on this account changes.
pub fn subject(name: &AccountName) -> Subject {
    Subject {
        kind: SubjectKind::Account,
        name: name.to_string(),
    }
}

pub async fn control_group(
    users: &dyn fartlek_platform::Accounts,
) -> fartlek_platform::Result<ControlGroup> {
    let group = users.control_group().await?;
    Ok(ControlGroup {
        name: group.name,
        makes_administrators: group.makes_administrators,
    })
}

pub fn rights(user: &User) -> Rights {
    Rights {
        root: user.is_root(),
        administrator: user.administrator,
        in_control_group: user.in_control_group,
    }
}

/// Finishes a change even if the caller hangs up, so that what is stored is also announced.
pub async fn to_the_end<T: Send + 'static>(
    change: impl Future<Output = Result<T, Problem>> + Send + 'static,
) -> Result<T, Problem> {
    // It fails only if it panicked or if the daemon is going away.
    tokio::spawn(change).await.unwrap_or(Err(Problem::Mistake))
}

fn log(requested_by: &RequestedBy, account: &str, user: Option<&UserName>, event: &str) {
    tracing::info!(
        account,
        account_user = user.map(UserName::as_str),
        uid = requested_by.uid,
        user = requested_by.name,
        "{event}"
    );
}

/// What clients reach accounts through.
pub struct Service {
    pub accounts: Accounts,
    pub managed: ManagedAccounts,
    pub operations: Operations,
}

impl Service {
    /// Where a user's home is, and whether that is on the storage volume, as far as either can be found
    /// out.
    async fn home_of(&self, user: &UserName) -> (String, Option<bool>) {
        let Ok(Some(user)) = self.accounts.users.user(user.as_str()).await else {
            return Default::default();
        };
        let shares = self.managed.storage().shares_volume_with(&user.home).await;
        (user.home.to_string_lossy().into_owned(), shares.ok())
    }
}

#[tonic::async_trait]
impl AccountsService for Service {
    async fn list_accounts(
        &self,
        _request: Request<api::ListAccountsRequest>,
    ) -> Result<Response<api::ListAccountsResponse>, Status> {
        let accounts = self.accounts.hub.accounts();
        Ok(Response::new(api::ListAccountsResponse {
            accounts: accounts.iter().map(|account| to_api(account)).collect(),
            default_path: self.managed.default_path().unwrap_or_default().to_owned(),
        }))
    }

    async fn adopt_account(
        &self,
        request: Request<api::AdoptAccountRequest>,
    ) -> Result<Response<api::AdoptAccountResponse>, Status> {
        let requested_by = requested_by(&request);
        let request = request.into_inner();
        let what = format!("adopt the user {:?} as an account", request.user);
        let this = self.accounts.clone();
        let adopted = to_the_end(async move {
            let requested_by = requested_by?;
            let known = this
                .adopt(Adoption {
                    name: AccountName::parse_new(&request.name)?,
                    user: UserName::parse(&request.user)?,
                    allow_administrator: request.allow_administrator,
                    path: search_path(&request.path)?,
                    dry_run: request.dry_run,
                })
                .await?;
            if !request.dry_run {
                let user = Some(&known.account.user);
                log(&requested_by, &request.name, user, "A user was adopted.");
            }
            Ok(known)
        });
        let known = adopted.await.map_err(|problem| problem.status(&what))?;
        // The user is an account by now, whatever can be found out about its home (ACC-28).
        let home = timeout(PATIENCE, self.home_of(&known.account.user)).await;
        let (home, is_on_storage_volume) = home.unwrap_or_default();
        Ok(Response::new(api::AdoptAccountResponse {
            account: Some(to_api(&known)),
            home,
            home_is_on_storage_volume: is_on_storage_volume,
        }))
    }

    async fn remove_account(
        &self,
        request: Request<api::RemoveAccountRequest>,
    ) -> Result<Response<api::RemoveAccountResponse>, Status> {
        let requested_by = requested_by(&request);
        let api::RemoveAccountRequest { name, dry_run } = request.into_inner();
        let what = format!("remove the account {name:?}");
        let this = self.accounts.clone();
        let removed = to_the_end(async move {
            let requested_by = requested_by?;
            if this.remove(&name, dry_run).await? {
                log(&requested_by, &name, None, "An account was removed.");
            }
            Ok(())
        });
        removed.await.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::RemoveAccountResponse {}))
    }

    async fn set_account_path(
        &self,
        request: Request<api::SetAccountPathRequest>,
    ) -> Result<Response<api::SetAccountPathResponse>, Status> {
        let requested_by = requested_by(&request);
        let api::SetAccountPathRequest { name, path } = request.into_inner();
        let what = format!("set the path of the account {name:?}");
        let this = self.accounts.clone();
        let set = to_the_end(async move {
            let (requested_by, account) = (requested_by?, existing_name(&name)?);
            let path = search_path(&path)?;
            let known = this.set_path(&account, path).await?;
            log(&requested_by, &name, None, "An account's path was set.");
            Ok(known)
        });
        let known = set.await.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::SetAccountPathResponse {
            account: Some(to_api(&known)),
        }))
    }

    async fn check_account_path(
        &self,
        request: Request<api::CheckAccountPathRequest>,
    ) -> Result<Response<api::CheckAccountPathResponse>, Status> {
        let api::CheckAccountPathRequest { name, path } = request.into_inner();
        let checked = existing_name(&name).and_then(|account| {
            search_path(&path)?;
            self.accounts.check_path(&account)
        });
        let what = format!("set the path of the account {name:?}");
        let known = checked.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::CheckAccountPathResponse {
            account: Some(to_api(&known)),
        }))
    }

    async fn create_account(
        &self,
        request: Request<api::CreateAccountRequest>,
    ) -> Result<Response<api::CreateAccountResponse>, Status> {
        let requested_by = requested_by(&request);
        let api::CreateAccountRequest {
            name,
            dry_run,
            path,
        } = request.into_inner();
        let created = async {
            let (requested_by, name) = (requested_by?, AccountName::parse_new(&name)?);
            let path = search_path(&path)?;
            let home = self.managed.home(&name);
            let mut known = self.managed.check_creation(&name).await?;
            known.account.path = path.clone().or(known.account.path);
            let account = to_api(&known);
            let operation_id = match dry_run {
                true => {
                    let free = self.accounts.claims.check_free(&subject(&name));
                    free.map_err(|Taken(holder)| Problem::Busy(holder))?;
                    0
                }
                false => {
                    let created = self
                        .managed
                        .create(&self.operations, name, path, requested_by);
                    created.await?
                }
            };
            Ok(api::CreateAccountResponse {
                account: Some(account),
                operation_id,
                home: home.to_string_lossy().into_owned(),
            })
        };
        let created: Result<_, Problem> = created.await;
        let what = format!("create the account {name:?}");
        created
            .map(Response::new)
            .map_err(|problem| problem.status(&what))
    }

    async fn check_account_deletion(
        &self,
        request: Request<api::CheckAccountDeletionRequest>,
    ) -> Result<Response<api::CheckAccountDeletionResponse>, Status> {
        let api::CheckAccountDeletionRequest { name, leave_data } = request.into_inner();
        let checked = async {
            let (operations, name) = (&self.operations, existing_name(&name)?);
            let checked = self.managed.check_deletion(operations, &name, leave_data);
            checked.await
        };
        let checked = checked.await;
        let what = format!("delete the account {name:?}");
        let Deletion {
            known,
            home,
            home_bytes,
        } = checked.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::CheckAccountDeletionResponse {
            account: Some(to_api(&known)),
            home: home.to_string_lossy().into_owned(),
            home_bytes,
        }))
    }

    async fn delete_account(
        &self,
        request: Request<api::DeleteAccountRequest>,
    ) -> Result<Response<api::DeleteAccountResponse>, Status> {
        let requested_by = requested_by(&request);
        let api::DeleteAccountRequest { name, leave_data } = request.into_inner();
        let started = async {
            let (requested_by, name) = (requested_by?, existing_name(&name)?);
            let (managed, operations) = (&self.managed, &self.operations);
            let deleted = managed.delete(operations, name, leave_data, requested_by);
            deleted.await
        };
        let started = started.await;
        let what = format!("delete the account {name:?}");
        let operation_id = started.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::DeleteAccountResponse { operation_id }))
    }
}

/// The `PATH` that a request names. An empty one is none.
fn search_path(path: &str) -> Result<Option<SearchPath>, Invalid> {
    match path {
        "" => Ok(None),
        path => SearchPath::parse(path).map(Some),
    }
}

/// The name of an account that has to be there. One that cannot be a name is not the name of
/// anything.
fn existing_name(name: &str) -> Result<AccountName, Problem> {
    AccountName::parse(name).map_err(|_| Problem::NoSuchAccount)
}

pub fn to_api(known: &KnownAccount) -> api::Account {
    let Account {
        name,
        kind,
        user,
        path,
    } = &known.account;
    let (kind, state) = match kind {
        AccountKind::Existing => (api::AccountKind::Existing, api::AccountState::Ready),
        AccountKind::Managed(managed) => {
            let state = match managed.state {
                ManagedState::Creating => api::AccountState::Creating,
                ManagedState::Ready => api::AccountState::Ready,
                ManagedState::Deleting => api::AccountState::Deleting,
            };
            (api::AccountKind::Managed, state)
        }
    };
    let (user_state, rights) = match known.status {
        UserStatus::Unknown => (api::UserState::Unspecified, Rights::default()),
        UserStatus::Missing => (api::UserState::Missing, Rights::default()),
        UserStatus::Present(rights) => (api::UserState::Present, rights),
    };
    api::Account {
        name: name.to_string(),
        kind: kind.into(),
        user: user.to_string(),
        user_state: user_state.into(),
        // Root is refused, so this is a user that became root since. It can do both.
        administrator: rights.administrator || rights.root,
        controls_daemon: rights.in_control_group || rights.root,
        state: state.into(),
        path: path.as_ref().map(ToString::to_string).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use fartlek_core::Target;
    use fartlek_core::account::Refused;
    use fartlek_core::runner::{Blocked, Identity, Run, Settings, State};
    use fartlek_platform::fake::{Call, FakePlatform, When};
    use tempfile::TempDir;

    use super::*;
    use crate::hub::Change;
    use crate::operations::Kinds;
    use crate::runners::new_mark;

    struct Machine {
        fake: FakePlatform,
        operations: Operations,
        accounts: Accounts,
        _dir: TempDir,
    }

    /// A machine with the user `ci`, and no accounts.
    async fn machine() -> Machine {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakePlatform::new(dir.path()).unwrap();
        fake.add_user("ci");
        let store = Store::open(dir.path()).await.unwrap();
        let hub = Hub::new(vec![], vec![]);
        let operations = Operations::resume(store.clone(), hub, &Kinds::new())
            .await
            .unwrap();
        Machine {
            accounts: Accounts::new(fake.platform().accounts, store, &operations),
            fake,
            operations,
            _dir: dir,
        }
    }

    impl Machine {
        async fn adopt(&self, name: &str, user: &str) -> Result<KnownAccount, Problem> {
            self.adopt_as(name, user, false).await
        }

        async fn adopt_as(
            &self,
            name: &str,
            user: &str,
            allow_administrator: bool,
        ) -> Result<KnownAccount, Problem> {
            let adoption = Adoption {
                name: AccountName::parse_new(name).unwrap(),
                user: UserName::parse(user).unwrap(),
                allow_administrator,
                path: None,
                dry_run: false,
            };
            self.accounts.adopt(adoption).await
        }

        /// Records an idle runner that uses the account `ci`.
        async fn add_runner(&self, name: &str) {
            let identity = Identity::new(
                RunnerName::parse(name).unwrap(),
                Target::parse("acme/web").unwrap(),
                AccountName::parse("ci").unwrap(),
                None,
                None,
            );
            let settings = Settings::new([], [], Run::Running).unwrap();
            let now = SystemTime::now();
            let runner = Runner::new(
                identity.unwrap(),
                new_mark().unwrap(),
                settings,
                State::Idle,
                now,
                1,
            );
            let hub = self.operations.hub().clone();
            let runners = Runners::new(self.accounts.store.clone(), hub);
            runners.record(runner).await.unwrap();
        }

        fn state(&self, runner: &str) -> State {
            let runner = self.operations.hub().runner(runner).unwrap();
            runner.state().clone()
        }
    }

    #[tokio::test]
    async fn acc_2_acc_27_a_user_is_the_same_before_during_and_after() {
        let machine = machine().await;
        let before = machine.fake.users();
        machine.adopt("builds", "ci").await.unwrap();
        assert_eq!(machine.fake.users(), before);
        assert!(machine.accounts.remove("builds", false).await.unwrap());
        assert_eq!(machine.fake.users(), before);
        assert_eq!(machine.accounts.store.accounts().await, Ok(vec![]));
    }

    #[tokio::test]
    async fn acc_10_acc_11_acc_12_who_is_refused_follows_from_what_the_system_says() {
        let machine = machine().await;
        for (name, administrator, in_control_group) in [
            ("boss", true, false),
            ("operator", false, true),
            ("both", true, true),
        ] {
            let user = machine.fake.add_user(name);
            machine.fake.put_user(User {
                administrator,
                in_control_group,
                ..user
            });
        }
        let refused = async |user: &str, allow| match machine.adopt_as("a", user, allow).await {
            Err(Problem::Refused(refusal)) => Some(refusal.reason),
            Ok(_) => None,
            other => panic!("{other:?}"),
        };
        for allow in [false, true] {
            assert_eq!(refused("root", allow).await, Some(Refused::Root));
            for user in ["operator", "both"] {
                assert_eq!(refused(user, allow).await, Some(Refused::ControlsDaemon));
            }
        }
        assert_eq!(refused("boss", false).await, Some(Refused::Administrator));
        assert_eq!(machine.operations.hub().accounts(), []);

        // As on macOS, the control group is named, and the flag is said not to help.
        machine.fake.let_administrators_control();
        let Err(Problem::Refused(refusal)) = machine.adopt_as("a", "both", true).await else {
            panic!("it was not refused");
        };
        assert!(refusal.why.contains("`admin`"), "{refusal:?}");
        assert!(refusal.next.contains("does not help here"), "{refusal:?}");

        assert_eq!(refused("boss", true).await, None);
        assert_eq!(machine.operations.hub().accounts().len(), 1);
    }

    /// Some systems let one user have several names. The names are two, and the user is one.
    #[tokio::test]
    async fn acc_5_two_names_for_one_user_id_are_one_user() {
        let machine = machine().await;
        let ci = machine.adopt("ci", "ci").await.unwrap();
        let first = machine.fake.users().into_iter().find(|u| u.name == "ci");
        let first = first.unwrap();
        for alias in ["builder", "robot"] {
            machine.fake.add_user(alias);
            machine.fake.put_user(User {
                name: alias.to_owned(),
                ..first.clone()
            });
        }
        for dry_run in [true, false] {
            let adoption = Adoption {
                name: AccountName::parse("other").unwrap(),
                user: UserName::parse("builder").unwrap(),
                allow_administrator: false,
                path: None,
                dry_run,
            };
            let refused = machine.accounts.adopt(adoption).await.unwrap_err();
            let Problem::Invalid(refused) = refused else {
                panic!("{refused:?}");
            };
            assert_eq!(refused.field, "user");
            assert_eq!(
                refused.why,
                "`builder` and `ci` are two names for one user id, and the account `ci` already \
                 stands for `ci`"
            );
            assert!(refused.next.contains("`ci`"), "{}", refused.next);
        }
        assert_eq!(machine.operations.hub().accounts(), [Arc::new(ci)]);
        assert_eq!(machine.accounts.store.accounts().await.unwrap().len(), 1);

        // A user with an id of its own is another user.
        machine.fake.add_user("desktop");
        machine.adopt("desktop", "desktop").await.unwrap();
        // If the system does not say who an account's user is, it may be this one.
        machine.fake.fail_after_calls(2, When::Before);
        let doubt = machine.adopt("other", "builder").await;
        assert!(matches!(doubt, Err(Problem::Platform(_))), "{doubt:?}");
        // Once no account stands for the user, either name will do, and only one of them, also when
        // both are asked for at once.
        machine.accounts.remove("ci", false).await.unwrap();
        let (one, other) = tokio::join!(
            machine.adopt("one", "builder"),
            machine.adopt("other", "robot")
        );
        assert!(one.is_ok() != other.is_ok(), "{one:?}, {other:?}");
    }

    /// If the system does not say what a user may do, the user is not taken.
    #[tokio::test]
    async fn acc_12_a_doubt_is_a_no() {
        let machine = machine().await;
        for call in [Call::User, Call::ControlGroup] {
            machine.fake.fail_next(call);
            let adopted = machine.adopt("ci", "ci").await;
            assert!(matches!(adopted, Err(Problem::Platform(_))), "{adopted:?}");
        }
        assert_eq!(machine.accounts.store.accounts().await, Ok(vec![]));
    }

    #[tokio::test]
    async fn dmn_41_one_change_at_a_time_to_an_account() {
        let machine = machine().await;
        let name = AccountName::parse("ci").unwrap();
        let claim = machine.accounts.claim(&name).unwrap();
        let adopted = machine.adopt("ci", "ci").await;
        assert!(matches!(adopted, Err(Problem::Busy(None))), "{adopted:?}");
        let removed = machine.accounts.remove("ci", false).await;
        assert!(matches!(removed, Err(Problem::Busy(None))), "{removed:?}");
        drop(claim);
        machine.adopt("ci", "ci").await.unwrap();
        machine.accounts.remove("ci", false).await.unwrap();
    }

    /// The daemon notices by itself, both ways.
    #[tokio::test(start_paused = true)]
    async fn acc_13_run_6_runners_are_blocked_while_their_user_is_gone() {
        let machine = machine().await;
        machine.adopt("ci", "ci").await.unwrap();
        machine.add_runner("web").await;
        let started = tokio::time::Instant::now();
        machine.accounts.keep_looking(&machine.operations);
        let mut changes = machine.operations.hub().subscribe().changes;
        let mut next = async || match changes.recv().await {
            Some(Change::Account(known)) => format!("{:?}", known.status),
            Some(Change::Runner(runner)) => runner.state().name().to_owned(),
            other => panic!("{other:?}"),
        };

        machine.fake.remove_user("ci");
        assert_eq!(next().await, "Missing");
        let after = started.elapsed();
        assert!(after >= Duration::from_secs(30) && after < Duration::from_secs(31));
        assert_eq!(next().await, "blocked");
        let missing = State::Blocked(Blocked::AccountMissing);
        assert_eq!(machine.state("web"), missing);
        let stored = machine.accounts.store.runners().await.unwrap();
        assert_eq!(stored[0].state(), &missing);

        machine.fake.add_user("ci");
        assert!(next().await.starts_with("Present"));
        assert_eq!(next().await, "starting");
    }

    #[tokio::test]
    async fn acc_13_nothing_is_blocked_because_the_system_does_not_answer() {
        let machine = machine().await;
        machine.adopt("ci", "ci").await.unwrap();
        machine.add_runner("web").await;
        machine.fake.fail_always(Call::User);
        machine.accounts.look().await;
        assert_eq!(machine.state("web"), State::Idle);
        let known = machine.operations.hub().accounts();
        assert_eq!(known[0].status, UserStatus::Unknown);
    }

    /// Looking whether a `PATH` could be set finds what setting it would find, and changes nothing.
    #[tokio::test]
    async fn cli_22_a_path_is_checked_as_it_is_set() {
        let machine = machine().await;
        let accounts = &machine.accounts;
        let ci = AccountName::parse("ci").unwrap();
        let path = || SearchPath::parse("/opt/tools").ok();
        assert!(matches!(
            accounts.check_path(&ci),
            Err(Problem::NoSuchAccount)
        ));
        let absent = accounts.set_path(&ci, path()).await;
        assert!(matches!(absent, Err(Problem::NoSuchAccount)));

        machine.adopt("ci", "ci").await.unwrap();
        let claim = machine.operations.claims().take(&subject(&ci), Some(7));
        assert!(matches!(
            accounts.check_path(&ci),
            Err(Problem::Busy(Some(7)))
        ));
        let busy = accounts.set_path(&ci, path()).await;
        assert!(matches!(busy, Err(Problem::Busy(Some(7)))));
        drop(claim);

        assert_eq!(accounts.check_path(&ci).unwrap().account.path, None);
        let set = accounts.set_path(&ci, path()).await.unwrap();
        assert_eq!(set.account.path, path());
    }

    #[tokio::test]
    async fn run_45_a_runner_that_something_else_is_changing_is_left_for_later() {
        let machine = machine().await;
        machine.adopt("ci", "ci").await.unwrap();
        machine.add_runner("web").await;
        machine.fake.remove_user("ci");
        let subject = Subject {
            kind: SubjectKind::Runner,
            name: "web".to_owned(),
        };
        let claim = machine.operations.claims().take(&subject, Some(1)).unwrap();
        machine.accounts.look().await;
        assert_eq!(machine.state("web"), State::Idle);
        drop(claim);
        machine.accounts.look().await;
        assert_eq!(
            machine.state("web"),
            State::Blocked(Blocked::AccountMissing)
        );
    }
}
