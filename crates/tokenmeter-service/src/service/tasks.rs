//! Tasks that the user starts and stops, with the usage recorded meanwhile.
use uuid::Uuid;

use super::{
    Service, ServiceError, State, cloud_assumptions, energy_views, is_label, lock, now_ms,
};
use crate::export::{self, ExportFormat};
use crate::profile::SourceName;
use crate::view::{TaskView, UsageRow};

pub(super) const LONGEST_NAME: usize = 80;

impl State {
    fn task_views(&self) -> Result<Vec<TaskView>, ServiceError> {
        self.readable()?;
        let (Some(profile), Some(store)) = (&self.profile, &self.store) else {
            return Ok(Vec::new());
        };
        let cloud = cloud_assumptions(&profile.preferences.energy_assumptions)
            .ok_or(ServiceError::Profile)?;
        let now = now_ms();
        let mut views = Vec::new();
        for task in store.tasks()? {
            let spans = task.spans(now);
            let mut rows = Vec::new();
            for name in SourceName::USAGE {
                let Some(settings) = profile.sources.get(&name) else {
                    continue;
                };
                let groups =
                    store.usage_in_periods(settings.scope, profile.host, &spans, &cloud)?;
                rows.extend(groups.into_iter().map(|group| UsageRow::new(name, group)));
            }
            let energy = energy_views(store.energy_in_periods(profile.host, &spans)?);
            let running = task.running_since().is_some();
            let last = task.periods.iter().filter_map(|(_, end)| *end).max();
            views.push(TaskView {
                id: task.id,
                name: task.name,
                running,
                started_ms: task
                    .periods
                    .iter()
                    .map(|(start, _)| *start)
                    .min()
                    .unwrap_or(0),
                stopped_ms: last.filter(|_| !running),
                periods: task.periods.len(),
                seconds: spans.iter().map(|(start, end)| end - start).sum::<i64>() / 1000,
                rows,
                energy,
            });
        }
        Ok(views)
    }
}

impl Service {
    /// Every task with its usage, the most recently started one first.
    pub fn tasks(&self) -> Result<Vec<TaskView>, ServiceError> {
        lock(&self.state).task_views()
    }

    /// Start a task, or continue the one with this name. It ends a different
    /// task that is running.
    pub fn start_task(&self, name: &str) -> Result<(), ServiceError> {
        if !is_label(name, LONGEST_NAME) {
            return Err(ServiceError::InvalidInput);
        }
        let mut state = lock(&self.state);
        // End open rows, so that no energy counts for the time before or after.
        state.flush_meter();
        let (_, store) = state.prepare(&self.config.data_dir, self.secrets.as_ref())?;
        store.start_task(name, now_ms()).map_err(limit)?;
        Ok(())
    }

    /// End the running task, if there is one.
    pub fn stop_task(&self) -> Result<(), ServiceError> {
        let mut state = lock(&self.state);
        state.flush_meter();
        state.readable()?;
        if let Some(store) = &mut state.store {
            store.stop_task(now_ms())?;
        }
        Ok(())
    }

    /// Forget a task. The usage recorded during it stays.
    pub fn delete_task(&self, id: Uuid) -> Result<(), ServiceError> {
        let mut state = lock(&self.state);
        state.readable()?;
        if let Some(store) = &mut state.store {
            store.delete_task(id)?;
        }
        Ok(())
    }

    /// Save the statistics of every task as a new file and return its name.
    pub fn export_tasks(&self, format: ExportFormat) -> Result<String, ServiceError> {
        let directory = self.config.export_dir.as_deref();
        let directory = directory.ok_or(ServiceError::Export)?;
        let tasks = self.tasks()?;
        let assumptions = self.preferences().energy_assumptions;
        export::write_tasks(directory, format, &tasks, &assumptions, now_ms())
    }
}

/// The store refuses a task beyond its limit as invalid.
fn limit(error: tokenmeter_core::storage::StoreError) -> ServiceError {
    match error {
        tokenmeter_core::storage::StoreError::Invalid => ServiceError::InvalidInput,
        other => other.into(),
    }
}
