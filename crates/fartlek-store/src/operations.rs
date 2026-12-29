//! Operations and their steps (DMN-42).

use std::time::{Duration, SystemTime};

use fartlek_core::operation::{
    Failure, Operation, OperationState, Reason, RequestedBy, Step, StepState, Subject, SubjectKind,
};
use rusqlite::types::Type;
use rusqlite::{Row, Transaction, params};

use crate::{Result, Store};

const OPERATION_STATES: [(OperationState, &str); 4] = [
    (OperationState::Running, "running"),
    (OperationState::Undoing, "undoing"),
    (OperationState::Succeeded, "succeeded"),
    (OperationState::Failed, "failed"),
];

const STEP_STATES: [(StepState, &str); 6] = [
    (StepState::Pending, "pending"),
    (StepState::Running, "running"),
    (StepState::Done, "done"),
    (StepState::Failed, "failed"),
    (StepState::Undoing, "undoing"),
    (StepState::Undone, "undone"),
];

impl Store {
    /// Every operation that is in progress or was kept, oldest first.
    pub async fn operations(&self) -> Result<Vec<Operation>> {
        self.read("read the operations in Fartlek's database", all)
            .await
    }

    /// The highest number any operation has had, or 0. It counts deleted ones.
    pub async fn last_operation_id(&self) -> Result<u64> {
        self.read("read the operations in Fartlek's database", |t| {
            t.query_row("SELECT id FROM last_operation", [], |row| number(row, 0))
        })
        .await
    }

    /// Keeps an operation as it is now, in place of what was kept of it before.
    pub async fn save_operation(&self, operation: &Operation) -> Result<()> {
        let operation = operation.clone();
        self.write("record an operation in Fartlek's database", move |t| {
            save(t, &operation)
        })
        .await
    }

    /// Deletes the operations that finished before a moment, and returns their numbers
    /// (DMN-44). One in progress is never deleted.
    pub async fn delete_operations_finished_before(&self, moment: SystemTime) -> Result<Vec<u64>> {
        self.write("delete old operations from Fartlek's database", move |t| {
            t.prepare("DELETE FROM operations WHERE finished_at < ?1 RETURNING id")?
                .query_map([milliseconds(moment)], |row| number(row, 0))?
                .collect()
        })
        .await
    }
}

fn save(t: &Transaction<'_>, operation: &Operation) -> rusqlite::Result<()> {
    let id = operation.id as i64;
    let failure = operation.failure.as_ref();
    t.execute(
        "INSERT INTO operations VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                                        ?14, ?15)
         ON CONFLICT (id) DO UPDATE SET
             state = excluded.state,
             failure_reason = excluded.failure_reason,
             failure_why = excluded.failure_why,
             failure_next = excluded.failure_next,
             failed_step = excluded.failed_step,
             finished_at = excluded.finished_at",
        params![
            id,
            operation.kind,
            operation.request,
            operation.what,
            operation.subject.kind.name(),
            operation.subject.name,
            operation.requested_by.uid,
            operation.requested_by.name,
            name_of(&OPERATION_STATES, operation.state),
            failure.map(|failure| failure.reason.name()),
            failure.map(|failure| &failure.why),
            failure.map(|failure| &failure.next),
            operation.failed_step,
            milliseconds(operation.started_at),
            operation.finished_at.map(milliseconds),
        ],
    )?;
    t.execute("UPDATE last_operation SET id = max(id, ?1)", [id])?;
    let mut statement = t.prepare(
        "INSERT INTO operation_steps VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT (operation_id, position) DO UPDATE SET
             state = excluded.state,
             started_at = excluded.started_at,
             ended_at = excluded.ended_at",
    )?;
    for (position, step) in (0_i64..).zip(&operation.steps) {
        statement.execute(params![
            id,
            position,
            step.name,
            step.title,
            !step.needs_secret,
            step.can_undo,
            name_of(&STEP_STATES, step.state),
            step.started_at.map(milliseconds),
            step.ended_at.map(milliseconds),
        ])?;
    }
    Ok(())
}

fn all(t: &Transaction<'_>) -> rusqlite::Result<Vec<Operation>> {
    let mut steps = t.prepare(
        "SELECT name, title, survives_restart, can_undo, state, started_at, ended_at
         FROM operation_steps WHERE operation_id = ?1 ORDER BY position",
    )?;
    t.prepare(
        "SELECT id, kind, request, what, subject_kind, subject_name, requested_by_uid,
                requested_by_name, state, failure_reason, failure_why, failure_next,
                failed_step, started_at, finished_at
         FROM operations ORDER BY id",
    )?
    .query_map([], |row| {
        let id: i64 = row.get(0)?;
        let failure = match row.get::<_, Option<String>>(9)? {
            None => None,
            Some(name) => Some(Failure {
                reason: Reason::from_name(&name).ok_or_else(|| unknown(9, &name))?,
                why: row.get(10)?,
                next: row.get(11)?,
            }),
        };
        let subject_kind: String = row.get(4)?;
        Ok(Operation {
            id: number(row, 0)?,
            kind: row.get(1)?,
            request: row.get(2)?,
            what: row.get(3)?,
            subject: Subject {
                kind: SubjectKind::from_name(&subject_kind)
                    .ok_or_else(|| unknown(4, &subject_kind))?,
                name: row.get(5)?,
            },
            requested_by: RequestedBy {
                uid: row.get(6)?,
                name: row.get(7)?,
            },
            state: state(&OPERATION_STATES, row, 8)?,
            steps: steps
                .query_map([id], read_step)?
                .collect::<rusqlite::Result<_>>()?,
            failure,
            failed_step: row.get(12)?,
            started_at: time(row.get(13)?),
            finished_at: row.get::<_, Option<i64>>(14)?.map(time),
        })
    })?
    .collect()
}

fn read_step(row: &Row<'_>) -> rusqlite::Result<Step> {
    Ok(Step {
        name: row.get(0)?,
        title: row.get(1)?,
        needs_secret: !row.get::<_, bool>(2)?,
        can_undo: row.get(3)?,
        state: state(&STEP_STATES, row, 4)?,
        started_at: row.get::<_, Option<i64>>(5)?.map(time),
        ended_at: row.get::<_, Option<i64>>(6)?.map(time),
    })
}

fn name_of<S: PartialEq>(names: &[(S, &'static str)], state: S) -> &'static str {
    // Every state is listed, which a test checks.
    names
        .iter()
        .find(|(known, _)| *known == state)
        .map_or("", |(_, name)| name)
}

fn state<S: Copy>(names: &[(S, &str)], row: &Row<'_>, column: usize) -> rusqlite::Result<S> {
    let found: String = row.get(column)?;
    names
        .iter()
        .find(|(_, name)| *name == found)
        .map(|(state, _)| *state)
        .ok_or_else(|| unknown(column, &found))
}

fn unknown(column: usize, value: &str) -> rusqlite::Error {
    let why = format!("this version of Fartlek does not know {value:?}");
    rusqlite::Error::FromSqlConversionFailure(column, Type::Text, why.into())
}

fn number(row: &Row<'_>, column: usize) -> rusqlite::Result<u64> {
    let found: i64 = row.get(column)?;
    u64::try_from(found).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(column, found))
}

fn milliseconds(time: SystemTime) -> i64 {
    let since = time.duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as i64)
}

fn time(milliseconds: i64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(milliseconds.max(0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fartlek_core::operation::{Plan, StepPlan};
    use tempfile::TempDir;

    fn at(second: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(second)
    }

    fn operation(id: u64, name: &str) -> Operation {
        let step = |name, needs_secret, can_undo| StepPlan {
            name,
            title: format!("Do {name}"),
            needs_secret,
            can_undo,
        };
        let plan = Plan {
            kind: "test",
            request: r#"{"name":"thing"}"#.to_owned(),
            what: "change the thing".to_owned(),
            subject: Subject {
                kind: SubjectKind::Pretend,
                name: name.to_owned(),
            },
            steps: vec![step("first", true, true), step("second", false, true)],
        };
        let requested_by = RequestedBy {
            uid: u32::MAX,
            name: "nick".to_owned(),
        };
        Operation::start(id, plan, requested_by, at(1))
    }

    /// An operation as it is after each change, from its start to its end.
    fn every_record() -> Vec<Operation> {
        let failure = Failure {
            reason: Reason::StepFailed,
            why: "it broke".to_owned(),
            next: "Fix it.".to_owned(),
        };
        let mut failing = operation(1, "a");
        let mut records = vec![failing.clone()];
        failing.step_done(at(2));
        records.push(failing.clone());
        let mut succeeding = operation(2, "b");
        succeeding.step_done(at(2));
        succeeding.step_done(at(3));
        records.push(succeeding);
        failing.step_failed(failure, at(3));
        records.push(failing.clone());
        failing.step_undone(at(4));
        records.push(failing.clone());
        failing.step_undone(at(5));
        records.push(failing);
        records
    }

    #[tokio::test]
    async fn dmn_42_every_record_of_an_operation_survives_the_daemon() {
        let dir = TempDir::new().unwrap();
        for record in every_record() {
            let store = Store::open(dir.path()).await.unwrap();
            store.save_operation(&record).await.unwrap();
            drop(store);

            let store = Store::open(dir.path()).await.unwrap();
            let kept = store.operations().await.unwrap();
            let kept = kept.into_iter().find(|kept| kept.id == record.id);
            assert_eq!(kept, Some(record));
        }
    }

    #[tokio::test]
    async fn dmn_41_the_store_refuses_a_second_operation_on_one_thing() {
        let dir = TempDir::new().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        let mut first = operation(1, "a");
        store.save_operation(&first).await.unwrap();
        store.save_operation(&operation(2, "b")).await.unwrap();
        let second = operation(3, "a");
        store.save_operation(&second).await.unwrap_err();

        first.step_done(at(2));
        first.step_done(at(3));
        store.save_operation(&first).await.unwrap();
        store.save_operation(&second).await.unwrap();
    }

    #[tokio::test]
    async fn dmn_44_only_what_finished_long_enough_ago_is_deleted() {
        let dir = TempDir::new().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        for (id, finished_at) in [(1, Some(10)), (2, Some(20)), (3, None)] {
            let mut operation = operation(id, &id.to_string());
            if let Some(second) = finished_at {
                operation.step_done(at(2));
                operation.step_done(at(second));
            }
            store.save_operation(&operation).await.unwrap();
        }

        let deleted = store.delete_operations_finished_before(at(20)).await;
        assert_eq!(deleted.unwrap(), [1]);
        let deleted = store.delete_operations_finished_before(at(1_000)).await;
        assert_eq!(deleted.unwrap(), [2]);

        let left = store.operations().await.unwrap();
        assert_eq!(left.iter().map(|left| left.id).collect::<Vec<_>>(), [3]);
        let steps = "SELECT count(*) FROM operation_steps";
        let steps = store.read("count", |t| t.query_row(steps, [], |row| row.get(0)));
        assert_eq!(steps.await, Ok(2), "the steps go with their operation");
    }

    #[tokio::test]
    async fn an_operation_s_number_is_never_used_again() {
        let dir = TempDir::new().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        assert_eq!(store.last_operation_id().await, Ok(0));
        let mut last = operation(7, "a");
        last.step_done(at(2));
        last.step_done(at(3));
        store.save_operation(&last).await.unwrap();
        let deleted = store.delete_operations_finished_before(at(4)).await;
        assert_eq!(deleted.unwrap(), [7]);
        assert_eq!(store.last_operation_id().await, Ok(7));
    }
}
