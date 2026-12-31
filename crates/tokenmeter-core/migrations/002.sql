-- A task is a name for the periods in which the user worked on it. Usage belongs
-- to a task by its time, so no event refers to one.
CREATE TABLE tasks (
    task_id TEXT PRIMARY KEY,
    name TEXT NOT NULL COLLATE NOCASE UNIQUE CHECK (length(name) BETWEEN 1 AND 80),
    created_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE task_periods (
    task_id TEXT NOT NULL REFERENCES tasks ON DELETE CASCADE,
    started_at_ms INTEGER NOT NULL,
    ended_at_ms INTEGER CHECK (ended_at_ms > started_at_ms),
    PRIMARY KEY (task_id, started_at_ms)
) STRICT;
-- One task at a time, so that no request counts for two of them.
CREATE UNIQUE INDEX idx_task_open ON task_periods(ended_at_ms IS NULL) WHERE ended_at_ms IS NULL;
