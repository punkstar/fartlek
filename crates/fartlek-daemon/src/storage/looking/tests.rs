use std::fs;

use fartlek_core::storage::StorageId;
use fartlek_platform::fake::{Call, Condition};

use super::*;
use crate::adding::tests::{Daemon, Machine, machine};
use crate::hub::{Change, Subscription};

impl Machine {
    /// Unplugs the volume that the storage root is on, and the operating system says so.
    pub fn unplug(&self) {
        self.fake.take_volume_away(&self.data()).unwrap();
    }

    pub fn plug_in(&self) {
        self.fake.bring_volume_back(&self.data()).unwrap();
    }

    /// Whether the volume is there changes, and nobody is told.
    pub fn move_volume_silently(&self) {
        let (at, away) = (self.data(), self.dir.path().join("silently-away"));
        match at.exists() {
            true => fs::rename(at, away).unwrap(),
            false => fs::rename(away, at).unwrap(),
        }
    }
}

fn subscribe(daemon: &Daemon) -> Subscription {
    daemon.operations.hub().subscribe()
}

/// Waits until a client is told that the storage root is there, or that it is not.
async fn told(client: &mut Subscription) -> bool {
    loop {
        if let Change::Storage(found) = client.changes.recv().await.unwrap() {
            return found.availability().is_ok();
        }
    }
}

#[tokio::test]
async fn sto_20_whatever_else_is_at_its_path_it_is_not_available() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let storage = &daemon.storage;
    assert!(storage.is_available());
    machine.unplug();
    assert!(storage.check().await.is_err(), "nothing is there");
    assert!(!storage.is_available());
    let data = machine.data();
    fs::create_dir(&data).unwrap();
    assert!(storage.check().await.is_err(), "an empty directory");
    let marker = storage.root().marker();
    for text in [&*StorageId::new(1).marker(), "hello"] {
        fs::write(&marker, text).unwrap();
        assert!(storage.check().await.is_err(), "{text}");
        assert!(!storage.is_available());
    }
    // It takes more than that everything else looks right.
    fs::remove_file(&marker).unwrap();
    for dir in ["runners", "homes", "logs", "cache"] {
        fs::create_dir(data.join(dir)).unwrap();
    }
    assert!(storage.check().await.is_err());
    fs::remove_dir_all(&data).unwrap();
    machine.plug_in();
    assert_eq!(storage.check().await, Ok(()));
    assert!(storage.is_available());
}

/// A daemon that starts before the volume is mounted knows that before it does anything else.
#[tokio::test]
async fn sto_25_a_daemon_that_starts_without_its_volume_knows_and_waits() {
    let machine = machine().await;
    machine.daemon().await.die().await;
    machine.unplug();
    let daemon = machine.daemon().await;
    assert!(!daemon.storage.is_available());
    let seen = subscribe(&daemon).storage.unwrap();
    assert_eq!((&seen.marker, &seen.volume), (&Marker::Absent, &None));
    assert!(!machine.data().exists());
    machine.plug_in();
    assert_eq!(daemon.storage.check().await, Ok(()));
}

/// The time passes by itself when nothing else is left to do, so this does not depend on how fast
/// anything is.
#[tokio::test(start_paused = true)]
async fn sto_23_it_is_seen_as_soon_as_the_system_tells_and_within_10_seconds_otherwise() {
    for silently in [false, true] {
        let machine = machine().await;
        let daemon = machine.daemon().await;
        daemon.storage.keep_looking(&daemon.operations, || async {});
        let mut client = subscribe(&daemon);
        // The first look is at once.
        tokio::time::sleep(Duration::from_secs(1)).await;
        for expected in [false, true, false] {
            let before = tokio::time::Instant::now();
            match (silently, expected) {
                (true, _) => machine.move_volume_silently(),
                (false, false) => machine.unplug(),
                (false, true) => machine.plug_in(),
            }
            assert_eq!(told(&mut client).await, expected);
            let after = before.elapsed();
            match silently {
                true => assert!(after <= LOOK_EVERY + Duration::from_secs(1), "{after:?}"),
                false => assert!(after < Duration::from_secs(1), "{after:?}"),
            }
        }
    }
}

/// Without mount events, looking is all there is.
#[tokio::test(start_paused = true)]
async fn sto_23_a_system_that_does_not_tell_is_looked_at_all_the_same() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    machine.fake.fail_always(Call::MountChanges);
    daemon.storage.keep_looking(&daemon.operations, || async {});
    let mut client = subscribe(&daemon);
    tokio::time::sleep(Duration::from_secs(1)).await;
    machine.unplug();
    assert!(!told(&mut client).await);
}

#[tokio::test]
async fn dmn_50_whoever_watches_is_told_once_when_the_storage_root_goes_or_comes_back() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let mut client = subscribe(&daemon);
    let first = client.storage.take().unwrap();
    assert_eq!(first.availability(), Ok(()));
    let mut news = || {
        let mut news = vec![];
        while let Ok(change) = client.changes.try_recv() {
            match change {
                Change::Storage(found) => news.push(found.availability().is_ok()),
                change => panic!("{change:?}"),
            }
        }
        news
    };
    daemon.storage.look().await;
    daemon.storage.check().await.unwrap();
    assert_eq!(news(), [] as [bool; 0]);
    machine.unplug();
    for _ in 0..2 {
        daemon.storage.look().await;
        daemon.storage.check().await.unwrap_err();
    }
    assert_eq!(news(), [false]);
    machine.plug_in();
    for _ in 0..2 {
        daemon.storage.check().await.unwrap();
        daemon.storage.look().await;
    }
    assert_eq!(news(), [true]);
    // One that comes later sees it as it is.
    assert_eq!(subscribe(&daemon).storage.unwrap(), first);
}

/// A volume that hangs keeps one thread, however often it is looked at.
#[tokio::test(start_paused = true)]
async fn sto_20_a_volume_that_never_answers_is_not_available_and_is_not_asked_again_and_again() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let root = daemon.storage.root();
    let (answer, answered) = tokio::sync::oneshot::channel();
    let marker = tokio::spawn(async { answered.await.unwrap() });
    let number = marker.id();
    let mut reading = Some(Reading {
        root: root.clone(),
        marker,
    });
    for _ in 0..3 {
        let marker = marker_of(&root, &mut reading).await;
        assert!(matches!(marker, Marker::Wrong(_)), "{marker:?}");
        assert_eq!(reading.as_ref().unwrap().marker.id(), number);
    }
    // It answers at last, with what was so then. What counts is what is so now.
    answer.send(Marker::Absent).unwrap();
    let id = daemon.storage.record().id.clone();
    assert_eq!(marker_of(&root, &mut reading).await, Marker::Id(id));
    assert!(reading.is_none());
}

/// Something else was mounted, or this volume was gone for less than a moment. What counts is the marker.
#[tokio::test(start_paused = true)]
async fn sto_23_a_mount_event_alone_says_nothing_about_the_storage_root() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    daemon.storage.keep_looking(&daemon.operations, || async {
        panic!("there is no news");
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    let other = machine.dir.path().join("other");
    fs::create_dir(&other).unwrap();
    machine.fake.take_volume_away(&other).unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    machine.fake.bring_volume_back(&other).unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(daemon.storage.is_available());

    // And the same event is news if the marker is gone by then.
    let mut client = subscribe(&daemon);
    fs::remove_file(daemon.storage.root().marker()).unwrap();
    machine.fake.take_volume_away(&other).unwrap();
    assert!(!told(&mut client).await);
}

#[tokio::test(start_paused = true)]
async fn sto_23_a_volume_gets_2_seconds_to_answer() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let root = daemon.storage.root();
    let id = daemon.storage.record().id.clone();
    for (takes, in_time) in [(1_900, true), (2_100, false)] {
        let answer = Marker::Id(id.clone());
        let mut reading = Some(Reading {
            root: root.clone(),
            marker: tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(takes)).await;
                answer
            }),
        });
        let marker = marker_of(&root, &mut reading).await;
        assert_eq!(matches!(marker, Marker::Id(_)), in_time, "{takes}");
    }
}

/// How much is free, the next time that a client is told something about storage, and after how long.
async fn told_free(client: &mut Subscription) -> (Option<u64>, Duration) {
    let before = Instant::now();
    loop {
        if let Change::Storage(found) = client.changes.recv().await.unwrap() {
            return (found.free, before.elapsed());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn sto_34_tui_20_whoever_watches_is_told_how_much_is_free() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let usual = Condition::default().free;
    let mut client = subscribe(&daemon);
    assert_eq!(client.storage.take().unwrap().free, Some(usual));
    daemon.storage.keep_looking(&daemon.operations, || async {});
    let set = |free| {
        machine.fake.set_condition(Condition {
            free,
            ..Condition::default()
        });
    };
    // What a person would see is told at the next look.
    set(5_000_000_000);
    let (free, after) = told_free(&mut client).await;
    assert_eq!(free, Some(5_000_000_000));
    assert!(after <= LOOK_EVERY + Duration::from_secs(1), "{after:?}");
    // Anything else within a minute, and not at every look.
    set(5_000_000_001);
    let (free, after) = told_free(&mut client).await;
    assert_eq!(free, Some(5_000_000_001));
    assert!(
        after > LOOK_EVERY && after <= Duration::from_secs(60),
        "{after:?}"
    );
    // That nothing has changed is not told at all.
    let waited = timeout(Duration::from_secs(600), told_free(&mut client)).await;
    assert!(waited.is_err(), "{waited:?}");
}

#[tokio::test]
async fn sto_34_how_much_is_free_is_not_known_without_storage_or_an_answer() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    machine.unplug();
    assert_eq!(daemon.storage.look().await.free, None);
    machine.plug_in();
    let usual = Condition::default().free;
    assert_eq!(daemon.storage.look().await.free, Some(usual));
    machine.fake.fail_always(Call::FreeSpace);
    let found = daemon.storage.look().await;
    assert_eq!((found.free, found.availability()), (None, Ok(())));
}
