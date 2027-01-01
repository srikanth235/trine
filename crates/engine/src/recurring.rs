//! A recurring grant authorizes only start windows for a named operation.
//! The ordinary worker owns the child, including recovery after interruption.
mod ledger;
mod run;

use crate::{
    engine::{Engine, fail, internal},
    now,
    text::time,
};
pub(crate) use ledger::{claim, save, settle};
use serde::{Deserialize, Serialize};
use trine_core::api::{Action, Change, Code, Failure};

const MAX_ACTIVE: usize = 32;
const MAX_ATTEMPTS: u8 = 3;
const RETRY_SECONDS: i64 = 60;

struct Schedule {
    start: i64,
    width: i64,
    period: i64,
    until: i64,
    limit: u32,
}

impl Schedule {
    // Separate shape from the approval-time clock check. Expired rows still
    // have to be readable during recovery and when a child finishes late.
    fn read(action: &Action) -> Result<Self, String> {
        let Action::Recurring {
            start: Some(start),
            minutes: Some(minutes),
            every_hours: Some(hours),
            until: Some(until),
            max_runs: Some(limit),
            plan: None,
            ..
        } = action
        else {
            return Err(
                "Give start, minutes, every_hours, until and max_runs. Use plan only to cancel."
                    .into(),
            );
        };
        if *start < 0
            || !(1..=60).contains(minutes)
            || !(1..=720).contains(hours)
            || !(1..=366).contains(limit)
            || until
                .checked_sub(*start)
                .is_none_or(|n| n < i64::from(*minutes) * 60)
            || *until > i64::MAX - 720 * 3600
        {
            return Err("Choose 1–60 minutes every 1–720 hours and 1–366 windows. The full first window must fit before expiry.".into());
        }
        Ok(Self {
            start: *start,
            width: i64::from(*minutes) * 60,
            period: i64::from(*hours) * 3600,
            until: *until,
            limit: *limit,
        })
    }
    fn windows(&self) -> impl Iterator<Item = (i64, i64)> + '_ {
        (0..self.limit).map_while(|i| {
            let start = self.start.checked_add(i64::from(i) * self.period)?;
            let end = start.checked_add(self.width)?;
            (end <= self.until).then_some((start, end))
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Progress {
    next: i64,
    end: i64,
    revision: Option<u64>,
    attempts: u8,
    retry_at: i64,
    runs: Vec<Run>,
}
#[derive(Serialize, Deserialize)]
struct Run {
    start: i64,
    end: i64,
    at: i64,
    change: Option<u64>,
    attempts: u8,
    outcome: String,
}
impl Progress {
    fn new(s: &Schedule, revision: Option<u64>) -> Self {
        Self {
            next: s.start,
            end: s.start + s.width,
            revision,
            attempts: 0,
            retry_at: 0,
            runs: Vec::new(),
        }
    }
    fn advance(
        &mut self,
        schedule: &Schedule,
        child: Option<u64>,
        outcome: &str,
        at: i64,
    ) -> Option<&'static str> {
        self.runs.push(Run {
            start: self.next,
            end: self.end,
            at,
            change: child,
            attempts: self.attempts,
            outcome: outcome.into(),
        });
        self.attempts = 0;
        self.retry_at = 0;
        self.next += schedule.period;
        self.end += schedule.period;
        if self.runs.len() >= schedule.limit as usize {
            Some("completed")
        } else if self.end > schedule.until {
            Some("expired")
        } else {
            None
        }
    }
}
struct Plan {
    change: Change,
    child: Option<u64>,
    stopped: Option<String>,
    progress: Progress,
    original: String,
}

impl Engine {
    fn check_windows(&self, requested: &[(i64, i64)]) -> Result<usize, Failure> {
        let plans = self.store.recurring_plans(true).map_err(internal)?;
        for plan in &plans {
            let schedule = Schedule::read(&plan.change.action).map_err(internal)?;
            let mut next = requested.iter().peekable();
            for (a, b) in schedule.windows().skip(plan.progress.runs.len()) {
                while next.peek().is_some_and(|(_, end)| *end <= a) {
                    next.next();
                }
                if next.peek().is_some_and(|(start, _)| *start < b) {
                    return fail(
                        Code::Invalid,
                        format!(
                            "The start window overlaps recurring plan {}. Read maintenance.",
                            plan.change.id
                        ),
                    );
                }
            }
        }
        Ok(plans.len())
    }

    pub(crate) fn check_recurring_overlap(&self, start: i64, end: i64) -> Result<(), Failure> {
        self.check_windows(&[(start, end)]).map(drop)
    }

    pub(crate) fn recurring_effect(&self, action: &Action) -> Result<String, Failure> {
        let Action::Recurring { task, app, .. } = action else {
            unreachable!()
        };
        if task == "cancel" {
            let Action::Recurring {
                plan: Some(id),
                app: None,
                start: None,
                minutes: None,
                every_hours: None,
                until: None,
                max_runs: None,
                ..
            } = action
            else {
                return fail(Code::Invalid, "Use cancel with only the recurring plan ID.");
            };
            if !self
                .store
                .recurring_plans(true)
                .map_err(internal)?
                .iter()
                .any(|p| p.change.id == *id)
            {
                return fail(
                    Code::Invalid,
                    "There is no active recurring plan with this ID.",
                );
            }
            return Ok(format!(
                "Cancel recurring plan {id}. Work already started may finish safely."
            ));
        }
        let schedule = match Schedule::read(action) {
            Ok(s) => s,
            Err(e) => return fail(Code::Invalid, e),
        };
        let at = now();
        if schedule.start + schedule.width <= at || schedule.until > at + 366 * 86400 {
            return fail(
                Code::Invalid,
                "Use an open or future first window and expire the plan within 366 days.",
            );
        }
        let windows: Vec<_> = schedule.windows().collect();
        if self.check_windows(&windows)? >= MAX_ACTIVE {
            return fail(
                Code::Invalid,
                "There are already 32 active recurring plans. Cancel an old plan first.",
            );
        }
        for (single, _, _) in self.store.windows(true).map_err(internal)? {
            if let Action::Schedule {
                start: Some(a),
                end: Some(b),
                ..
            } = single.action
                && windows.iter().any(|(start, end)| a < *end && *start < b)
            {
                return fail(
                    Code::Invalid,
                    format!("The plan overlaps maintenance window {}.", single.id),
                );
            }
        }
        let effect=match (task.as_str(),app.as_deref()){
            ("backup",None) if self.config().backup.is_some()=>
                "Back up every app in the configured repository. Each app may stop briefly. A partial backup stops this plan".into(),
            ("restart"|"update"|"drill",Some(name))=>{
                self.objective_permits(task,Some(name))?;
                let current=self.present(name)?;
                if current.removed || (!current.wanted && task!="drill"){
                    return fail(Code::Invalid,"Select an installed app. Restart and update require a running app.");
                }
                let revision=current.last;
                match task.as_str(){
                    "restart"=>format!("Restart {name} only at revision {revision}, briefly interrupting service"),
                    "update"=>{
                        self.catalog_patch(&current)?;
                        format!("Apply only newer catalog patches on the same major and minor line to {name}, starting at {} revision {revision}. Each patch requires a backup of that revision and may restart the app and migrate data. An unexpected revision or permission change stops the plan",current.version())
                    }
                    _=>{
                        if self.config().backup.is_none(){return fail(Code::Invalid,"Configure backups before scheduling a storage drill.");}
                        format!("Test the newest repository copy of {name} at revision {revision} in temporary storage. {} The live app stays in place",crate::engine::DRILL_WARNING)
                    }
                }
            }
            _=>return fail(Code::Invalid,"Choose restart, update or drill with an app, or backup without an app after setting up backups."),
        };
        Ok(format!(
            "{effect}. Up to {} start windows of {} minutes every {} hours from {} ({}) until {} ({}). Work may finish later. Missed windows count. A busy server can retry twice, one minute apart, before starting. A failed or rolled-back action stops the plan.",
            windows.len(),
            schedule.width / 60,
            schedule.period / 3600,
            time(schedule.start),
            schedule.start,
            time(schedule.until),
            schedule.until
        ))
    }
}
