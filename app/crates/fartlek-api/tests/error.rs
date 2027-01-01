//! What errors and secrets look like to a client.

use fartlek_api::daemon::v1::{Error, Reason};
use fartlek_api::runners::v1::Secret;
use fartlek_api::simulation::v1::StartPretendOperationRequest;
use tonic::{Code, Status};

#[test]
fn dmn_33_an_error_keeps_its_reason_in_a_status() {
    let error = Error {
        reason: Reason::OperationInProgress.into(),
        what: "start the runner ios-app".to_owned(),
        why: "operation 7 is changing it".to_owned(),
        next: "Wait for it.".to_owned(),
        field: String::new(),
        operation_id: 7,
    };

    let status = error.clone().into_status(Code::FailedPrecondition);

    assert_eq!(
        status.message(),
        "Could not start the runner ios-app, because operation 7 is changing it. Wait for it."
    );
    assert_eq!(Error::from_status(&status), Some(error));
    assert_eq!(Error::from_status(&Status::unavailable("gone")), None);
    let nonsense = Status::with_details(Code::Internal, "", vec![255; 9].into());
    assert_eq!(Error::from_status(&nonsense), None);
}

#[test]
fn dmn_35_a_request_can_be_printed_without_its_secret() {
    let request = StartPretendOperationRequest {
        name: "thing".to_owned(),
        secret: Some(Secret {
            value: "ghs_not_a_real_token".to_owned(),
        }),
        ..Default::default()
    };
    let printed = format!("{request:?} {request:#?}");
    assert!(printed.contains("[secret]"), "{printed}");
    assert!(!printed.contains("ghs_"), "{printed}");
}
