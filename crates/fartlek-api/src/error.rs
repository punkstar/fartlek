//! How an [`Error`] travels in a gRPC status (DMN-33).

use prost::Message;
use prost_types::Any;
use tonic::{Code, Status};

use crate::daemon::v1::Error;

const TYPE_URL: &str = "type.googleapis.com/fartlek.daemon.v1.Error";

impl Error {
    /// What a person reads.
    pub fn sentence(&self) -> String {
        let Self {
            what, why, next, ..
        } = self;
        format!("Could not {what}, because {why}. {next}")
    }

    /// A status that carries this error.
    pub fn into_status(self, code: Code) -> Status {
        let message = self.sentence();
        let details = tonic_types::Status {
            code: code.into(),
            message: message.clone(),
            details: vec![Any {
                type_url: TYPE_URL.to_owned(),
                value: self.encode_to_vec(),
            }],
        };
        Status::with_details(code, message, details.encode_to_vec().into())
    }

    /// The error a status carries. `None` when it does not come from the daemon's own code,
    /// such as when the connection was lost.
    pub fn from_status(status: &Status) -> Option<Self> {
        let details = tonic_types::Status::decode(status.details()).ok()?;
        let error = details
            .details
            .iter()
            .find(|any| any.type_url == TYPE_URL)?;
        Self::decode(error.value.as_slice()).ok()
    }
}
