//! What a client is told when it cannot connect.

use std::io::ErrorKind;
use std::os::unix::net::UnixListener;

use fartlek_api::daemon::v1::daemon_service_server::SERVICE_NAME;

#[tokio::test]
async fn a_failed_connection_says_which_case_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");

    let missing = fartlek_api::connect(&socket).await.unwrap_err();
    assert_eq!(missing.source.kind(), ErrorKind::NotFound);
    assert!(missing.to_string().contains("daemon.sock"), "{missing}");

    drop(UnixListener::bind(&socket).unwrap());
    let dead = fartlek_api::connect(&socket).await.unwrap_err();
    assert_eq!(dead.source.kind(), ErrorKind::ConnectionRefused);
}

#[test]
fn the_api_version_is_the_one_in_the_package_names() {
    let expected = format!("fartlek.daemon.{}.DaemonService", fartlek_api::API_VERSION);
    assert_eq!(SERVICE_NAME, expected);
}
