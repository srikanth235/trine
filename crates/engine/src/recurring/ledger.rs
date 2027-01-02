//! Participate in the engine's existing transactions. An interrupted worker
//! remains attached to its plan until normal recovery settles the child.
use super::{MAX_ATTEMPTS, Plan, Progress, Schedule};
use crate::{
    backup::Ledger,
    engine::{Engine, place},
    now,
    record::App,
    store::Store,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use trine_core::api::{Action, Actor, Change, State};

type Result<T = ()> = std::result::Result<T, String>;
fn error(e: impl std::fmt::Display) -> String {
    format!("Recurring maintenance records: {e}")
}

pub(crate) fn save(db: &Connection, change: &Change, before: Option<&App>) -> Result {
    if let Action::Recurring { plan: Some(id), .. } = &change.action {
        db.execute(
            "update recurring set stopped='cancelled' where id=?1 and stopped is null",
            [*id as i64],
        )
        .map_err(error)?;
    } else {
        let schedule = Schedule::read(&change.action)?;
        let progress = Progress::new(&schedule, before.map(|app| app.last));
        db.execute(
            "insert into recurring(id,progress) values(?1,?2)",
            params![
                change.id as i64,
                serde_json::to_string(&progress).map_err(error)?
            ],
        )
        .map_err(error)?;
    }
    Ok(())
}

// Run within add_change. Revocation, expiry or a competing tick makes the
// entire child insertion roll back before a worker can touch the machine.
pub(crate) fn claim(db: &Connection, plan: u64, child: u64) -> Result<bool> {
    let changed=db.execute(
        "update recurring set child=?2, progress=json_set(progress,'$.attempts',json_extract(progress,'$.attempts')+1)
         where id=?1 and child is null and stopped is null
           and json_extract(progress,'$.next')<=?3 and json_extract(progress,'$.end')>?3
           and json_extract(progress,'$.retry_at')<=?3 and json_extract(progress,'$.attempts')<?4",
        params![plan as i64,child as i64,now(),MAX_ATTEMPTS]).map_err(error)?;
    Ok(changed == 1)
}

fn complete_backup(db: &Connection, change: &Change) -> Result<bool> {
    // A successful backup worker can still have skipped an app or found
    // damage. Inspect that run's ledger before a later backup replaces it.
    let raw: Option<String> = db
        .query_row("select value from setting where name='backup'", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(error)?;
    Ok(raw
        .and_then(|s| serde_json::from_str::<Ledger>(&s).ok())
        .is_some_and(|ledger| {
            ledger.last_good.is_some_and(|at| at >= change.created)
                && ledger.failed.is_none()
                && ledger.skipped.is_empty()
                && ledger.damaged.is_none()
        }))
}

pub(crate) fn settle(db: &Connection, child: &Change) -> Result {
    if !child.state.is_final() {
        return Ok(());
    }
    let Some((shown,progress))=db.query_row(
        "select c.shown,r.progress from recurring r join change c on c.id=r.id where r.child=?1",
        [child.id as i64],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional().map_err(error)?
        else{return Ok(())};
    let mut progress: Progress = serde_json::from_str(&progress).map_err(error)?;
    let parent: Change = serde_json::from_str(&shown).map_err(error)?;
    let schedule = Schedule::read(&parent.action)?;
    let outcome = match child.state {
        State::Done if matches!(child.action, Action::Backup) && !complete_backup(db, child)? => {
            "incomplete_backup"
        }
        State::Done => {
            // A restart or a restore test keeps the working revision unchanged.
            if matches!(child.action, Action::Apply { .. }) {
                progress.revision = Some(child.id);
            }
            "done"
        }
        State::RolledBack => "rolled_back",
        _ => "failed",
    };
    let done = progress.advance(
        &schedule,
        Some(child.id),
        outcome,
        child.finished.unwrap_or_else(now),
    );
    let stop = if outcome == "done" {
        done
    } else {
        Some(outcome)
    };
    db.execute(
        "update recurring set progress=?2,child=null,stopped=coalesce(stopped,?3) where child=?1",
        params![
            child.id as i64,
            serde_json::to_string(&progress).map_err(error)?,
            stop
        ],
    )
    .map_err(error)?;
    Ok(())
}

impl Store {
    pub(super) fn recurring_plans(&self, active: bool) -> Result<Vec<Plan>> {
        let rows = {
            let db = self.db();
            let mut query=db.prepare(
                "select r.id,c.shown,r.child,r.stopped,r.progress from recurring r join change c on c.id=r.id
                 where r.stopped is null or r.id in
                  (select id from recurring where ?1=0 and stopped is not null order by id desc limit 40)
                 order by r.id desc").map_err(error)?;
            query
                .query_map([active], |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u64,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<i64>>(2)?.map(|id| id as u64),
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                })
                .map_err(error)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(error)?
        };
        rows.into_iter()
            .map(|(id, shown, child, stopped, original)| {
                let mut change: Change = serde_json::from_str(&shown).map_err(error)?;
                change.id = id;
                let progress = serde_json::from_str(&original).map_err(error)?;
                Ok(Plan {
                    change,
                    child,
                    stopped,
                    progress,
                    original,
                })
            })
            .collect()
    }
    pub(super) fn maintenance_busy(&self) -> Result<bool> {
        self.db()
            .query_row(
                "select exists(
            select 1 from change where state='running' and id in (
                select child from recurring where child is not null
                union all select child from maintenance where child is not null))",
                [],
                |r| r.get(0),
            )
            .map_err(error)
    }
    // A stale tick cannot overwrite a cancellation, a claim or a newer result.
    pub(super) fn update_recurring(&self, plan: &Plan, reason: Option<&str>) -> Result {
        let progress = serde_json::to_string(&plan.progress).map_err(error)?;
        self.db()
            .execute(
                "update recurring set progress=?2,stopped=?3 where id=?1
              and stopped is null and child is null and progress=?4",
                params![plan.change.id as i64, progress, reason, plan.original],
            )
            .map_err(error)?;
        Ok(())
    }
}

impl Engine {
    pub(crate) fn stop_recurring(&self, device: Option<&str>) -> Result {
        for plan in self.store.recurring_plans(true)? {
            if matches!(plan.change.by, Actor::Agent { .. })
                && device.is_none_or(|name| place(&plan.change.by) == Some(name))
            {
                self.store.db().execute(
                    "update recurring set stopped='Access changed.' where id=?1 and stopped is null",
                    [plan.change.id as i64]).map_err(error)?;
            }
        }
        Ok(())
    }

    pub(crate) fn recurring_report(&self) -> Result<Vec<Value>> {
        Ok(self
            .store
            .recurring_plans(false)?
            .into_iter()
            .map(|plan| {
                let stopped = plan.stopped.as_deref();
                let p = plan.progress;
                let state = match stopped {
                    Some("completed" | "expired" | "cancelled") => stopped.unwrap_or_default(),
                    Some(_) => "stopped",
                    None if plan.child.is_some() => "running",
                    None if p.retry_at > 0 => "retrying",
                    None => "scheduled",
                };
                let waiting = stopped.is_none() && plan.child.is_none();
                json!({"plan":plan.change.id,"by":plan.change.by,"schedule":plan.change.action,
                "state":state,"reason":stopped,"change":plan.child,"revision":p.revision,
                "next":waiting.then_some(p.next),"end":waiting.then_some(p.end),
                "retry_at":(waiting && p.retry_at>0).then_some(p.retry_at),"attempts":p.attempts,
                "attempt_limit":MAX_ATTEMPTS,"windows_used":p.runs.len(),
                "runs":p.runs.iter().rev().take(12).collect::<Vec<_>>()})
            })
            .collect())
    }
}
