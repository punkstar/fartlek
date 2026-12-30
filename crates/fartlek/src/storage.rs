//! What the daemon knows of the storage root, as commands show it.

use std::time::Duration;

use anstyle::{AnsiColor, Style};
use fartlek_api::storage::v1::storage_service_client::StorageServiceClient;
use fartlek_api::storage::v1::{GetStorageRequest, MarkerState, Storage, Volume};
use serde::Serialize;
use tonic::transport::Channel;

use crate::accounts::answer_within;
use crate::daemon::Client;
use crate::failure::{Exit, Failure};

/// How long the daemon gets for a call about storage. A volume can be slow, and the daemon stops
/// waiting for one before that.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// The storage root. The fields are what `--json` prints, so they are only ever added to (CLI-2).
#[derive(Serialize)]
pub struct Entry {
    pub path: String,
    /// What it is known by. `null` if it would only get one.
    pub id: Option<String>,
    /// `matches` if the directory is the storage root. `missing`, `another` or `unreadable` if it is
    /// not there, and `unknown` if only a newer Fartlek knows.
    pub marker: &'static str,
    /// Why the marker cannot be read. It completes "because …".
    pub marker_why: Option<String>,
    /// The volume it is on now. `null` if there is nothing at the path or if nobody can tell.
    pub volume: Option<OnVolume>,
    /// The id of the volume it was on when it became the storage root.
    pub recorded_volume: String,
}

/// A volume.
#[derive(Serialize)]
pub struct OnVolume {
    pub id: String,
    pub mounted_at: String,
    pub filesystem: String,
    pub network: bool,
    pub ignores_ownership: bool,
}

impl OnVolume {
    fn new(volume: Volume) -> Self {
        Self {
            id: volume.id,
            mounted_at: volume.mounted_at,
            filesystem: volume.filesystem,
            network: volume.is_network,
            ignores_ownership: volume.ignores_ownership,
        }
    }

    pub fn words(&self) -> String {
        let OnVolume {
            id,
            mounted_at,
            filesystem,
            ..
        } = self;
        format!("{mounted_at}, {filesystem}, {id}")
    }
}

impl Entry {
    pub fn new(storage: Storage) -> Self {
        let some = |text: String| (!text.is_empty()).then_some(text);
        Self {
            marker: match storage.marker() {
                MarkerState::Matches => "matches",
                MarkerState::Missing => "missing",
                MarkerState::Another => "another",
                MarkerState::Unreadable => "unreadable",
                MarkerState::Unspecified => "unknown",
            },
            path: storage.path,
            id: some(storage.id),
            marker_why: some(storage.marker_why),
            volume: storage.volume.map(OnVolume::new),
            recorded_volume: storage.recorded_volume_id,
        }
    }

    /// What there is to say about its marker, in a few words.
    pub fn marker_words(&self) -> (&'static str, Style) {
        let bad = AnsiColor::Yellow.on_default();
        match self.marker {
            "matches" => ("there, and matches", AnsiColor::Green.on_default()),
            "missing" => ("missing", bad),
            "another" => ("another storage root's", bad),
            "unreadable" => ("cannot be read", bad),
            _ => ("not known", Style::new()),
        }
    }

    /// Says that the directory is not the storage root now, if it is not.
    pub fn warning(&self) -> Option<String> {
        let path = &self.path;
        let why = match (self.marker, &self.marker_why) {
            ("missing", _) => "there is no marker file".to_owned(),
            ("another", _) => "its marker file is the one of another storage root".to_owned(),
            ("unreadable", Some(why)) => why.clone(),
            _ => return None,
        };
        Some(format!(
            "What is at {path} now is not the storage root, because {why}. If it is on a volume of \
             its own, make sure that this is mounted where it was. Fartlek puts nothing there until \
             then."
        ))
    }
}

pub fn service(client: &Client) -> StorageServiceClient<Channel> {
    StorageServiceClient::new(client.channel.clone())
}

/// Makes sure that the storage root is there, before anything is asked of GitHub for a command that
/// needs it. The daemon looks again. One that does not know storage says nothing here.
pub async fn require(client: &Client, what: &str) -> Result<(), Failure> {
    let mut service = service(client);
    let call = service.get_storage(GetStorageRequest {});
    let Ok(found) = answer_within(PATIENCE, what, call).await else {
        return Ok(());
    };
    let storage = found.storage.unwrap_or_default();
    if storage.unavailable_why.is_empty() {
        return Ok(());
    }
    Err(Failure {
        exit: Exit::CommandFailed,
        what: what.to_owned(),
        why: storage.unavailable_why,
        next: format!(
            "{} Once it is, run the command again.",
            storage.unavailable_next
        ),
    })
}

/// Asks the daemon for the storage root.
pub async fn get(client: &Client) -> Result<Entry, Failure> {
    let mut service = service(client);
    let call = service.get_storage(GetStorageRequest {});
    let found = answer_within(PATIENCE, "look at the storage root", call).await?;
    Ok(Entry::new(found.storage.unwrap_or_default()))
}
