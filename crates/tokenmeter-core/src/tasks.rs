//! Named tasks and the periods in which the user worked on them. Usage belongs
//! to a task by its time, so tasks can change without touching any usage.
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::storage::{Store, StoreError};

/// Far more than one person needs, and few enough to read at once.
pub const MAX_TASKS: i64 = 1_000;
const MAX_PERIODS: i64 = 1_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Task {
    pub id: Uuid,
    pub name: String,
    /// Start and end in UTC, oldest first. A period without an end is running.
    pub periods: Vec<(i64, Option<i64>)>,
}

impl Task {
    pub fn running_since(&self) -> Option<i64> {
        self.periods
            .iter()
            .find(|(_, end)| end.is_none())
            .map(|(start, _)| *start)
    }

    /// The periods until now, in order and without overlap.
    pub fn spans(&self, now_ms: i64) -> Vec<(i64, i64)> {
        spans(&self.periods, now_ms)
    }
}

/// Periods until now, in order and without overlap. They come in order of their
/// start, but a changed clock can make them overlap.
pub fn spans(periods: &[(i64, Option<i64>)], now_ms: i64) -> Vec<(i64, i64)> {
    let mut spans = Vec::<(i64, i64)>::new();
    for (start, end) in periods {
        let end = end.unwrap_or(now_ms);
        match spans.last_mut() {
            Some(last) if *start <= last.1 => last.1 = last.1.max(end),
            _ if end > *start => spans.push((*start, end)),
            _ => {}
        }
    }
    spans
}

impl Store {
    /// Every task, the most recently started one first.
    pub fn tasks(&self) -> Result<Vec<Task>, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT task_id,name,started_at_ms,ended_at_ms FROM tasks JOIN task_periods USING(task_id)
             ORDER BY max(started_at_ms) OVER (PARTITION BY task_id) DESC,task_id,started_at_ms",
        )?;
        let mut rows = statement.query([])?;
        let mut tasks = Vec::<Task>::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let id = Uuid::parse_str(&id).map_err(|_| StoreError::Schema)?;
            let period = (row.get(2)?, row.get(3)?);
            match tasks.last_mut() {
                Some(task) if task.id == id => task.periods.push(period),
                _ => tasks.push(Task {
                    id,
                    name: row.get(1)?,
                    periods: vec![period],
                }),
            }
        }
        Ok(tasks)
    }

    /// The name and start of the task that is running now.
    pub fn running_task(&self) -> Result<Option<(String, i64)>, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT name,started_at_ms FROM task_periods JOIN tasks USING(task_id)
             WHERE ended_at_ms IS NULL",
        )?;
        let running = statement.query_row([], |row| Ok((row.get(0)?, row.get(1)?)));
        Ok(running.optional()?)
    }

    /// Start a task, or continue the one with this name. A different task that is
    /// running ends at the same moment.
    pub fn start_task(&mut self, name: &str, now_ms: i64) -> Result<Uuid, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let known: Option<String> = tx
            .query_row("SELECT task_id FROM tasks WHERE name=?", [name], |r| {
                r.get(0)
            })
            .optional()?;
        let id = match known {
            Some(id) => Uuid::parse_str(&id).map_err(|_| StoreError::Schema)?,
            None => {
                let tasks: i64 = tx.query_row("SELECT count(*) FROM tasks", [], |r| r.get(0))?;
                if tasks >= MAX_TASKS {
                    return Err(StoreError::Invalid);
                }
                let id = Uuid::new_v4();
                tx.execute(
                    "INSERT INTO tasks(task_id,name,created_at_ms) VALUES(?,?,?)",
                    params![id.to_string(), name, now_ms],
                )?;
                id
            }
        };
        let key = id.to_string();
        tx.execute(
            "UPDATE task_periods SET ended_at_ms=max(?1,started_at_ms+1)
             WHERE ended_at_ms IS NULL AND task_id<>?2",
            params![now_ms, key],
        )?;
        let (periods, running, last): (i64, bool, Option<i64>) = tx.query_row(
            "SELECT count(*),count(*)>count(ended_at_ms),max(started_at_ms)
             FROM task_periods WHERE task_id=?",
            [&key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if !running {
            // Stopped just now, or the clock was set back: go on with that period.
            let resumed = tx.execute(
                "UPDATE task_periods SET ended_at_ms=NULL
                 WHERE task_id=?1 AND started_at_ms=?2 AND ended_at_ms>=?3",
                params![key, last, now_ms],
            )?;
            if resumed == 0 {
                if periods >= MAX_PERIODS {
                    return Err(StoreError::Invalid);
                }
                tx.execute(
                    "INSERT INTO task_periods(task_id,started_at_ms) VALUES(?,?)",
                    params![key, now_ms],
                )?;
            }
        }
        tx.commit()?;
        Ok(id)
    }

    /// End the running task. False if there is none.
    pub fn stop_task(&mut self, now_ms: i64) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE task_periods SET ended_at_ms=max(?1,started_at_ms+1) WHERE ended_at_ms IS NULL",
            [now_ms],
        )?;
        Ok(changed > 0)
    }

    /// Forget a task and its periods. The usage recorded in them stays.
    pub fn delete_task(&mut self, id: Uuid) -> Result<bool, StoreError> {
        let changed = self
            .conn
            .execute("DELETE FROM tasks WHERE task_id=?", [id.to_string()])?;
        Ok(changed > 0)
    }
}
