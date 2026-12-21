//! Collects tokio-console updates and renders the task list view.

use std::{
    cmp::Ordering,
    collections::HashMap,
    fmt::Write as _,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use console_api::{
    Field, Location, Metadata,
    instrument::{self, instrument_client::InstrumentClient},
    tasks,
};

use crate::platform::errors::{AppError, ErrorCode};

use super::tokio_console_addr;

const HEADERS: [&str; 12] = [
    "Warn", "ID", "State", "Name", "Total", "Busy", "Sched", "Idle", "Polls", "Kind", "Location",
    "Fields",
];
const RIGHT_ALIGNED: [bool; 12] = [
    false, true, false, false, true, true, true, true, true, false, false, false,
];

/// Captures tokio-console task updates for `seconds` and renders them as the
/// tokio-console task list view.
pub async fn task_trace(seconds: u64) -> Result<String, AppError> {
    let addr = tokio_console_addr().ok_or_else(|| {
        AppError::new(
            ErrorCode::Unavailable,
            "tokio-console is disabled; unset TOKIO_CONSOLE_ENABLE=0 and restart the service",
        )
    })?;
    let mut client = InstrumentClient::connect(format!("http://{addr}"))
        .await
        .map_err(|error| AppError::internal(error).context("connect tokio-console"))?;
    let mut stream = client
        .watch_updates(instrument::InstrumentRequest {})
        .await
        .map_err(|error| AppError::internal(error).context("watch tokio-console updates"))?
        .into_inner();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    let mut state = TraceState::default();
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let update = match tokio::time::timeout(remaining, stream.message()).await {
            Ok(Ok(Some(update))) => update,
            Ok(Ok(None)) => break,
            Ok(Err(error)) => {
                return Err(AppError::internal(error).context("read tokio-console trace"));
            }
            Err(_) => break,
        };
        state.apply(&update);
    }
    Ok(state.render())
}

#[derive(Default)]
struct TraceState {
    metadata: HashMap<u64, Metadata>,
    tasks: HashMap<u64, TaskSnapshot>,
    now: Option<SystemTime>,
    dropped_events: u64,
}

struct TaskSnapshot {
    span_id: u64,
    task_id: Option<u64>,
    name: Option<String>,
    kind: String,
    location: String,
    fields: Vec<(String, String)>,
    stats: TaskStats,
}

#[derive(Clone, Copy, Default)]
struct TaskStats {
    created_at: Option<SystemTime>,
    dropped_at: Option<SystemTime>,
    polls: u64,
    busy: Duration,
    scheduled: Duration,
    last_poll_started: Option<SystemTime>,
    last_poll_ended: Option<SystemTime>,
    last_wake: Option<SystemTime>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TaskState {
    Running,
    Scheduled,
    Idle,
    Completed,
}

impl TaskState {
    fn label(self) -> &'static str {
        match self {
            Self::Running => "RUNNING",
            Self::Scheduled => "SCHED",
            Self::Idle => "IDLE",
            Self::Completed => "DONE",
        }
    }
}

impl TraceState {
    fn apply(&mut self, update: &instrument::Update) {
        if let Some(now) = update.now.as_ref().and_then(timestamp_to_system_time) {
            self.now = Some(now);
        }
        if let Some(registered) = &update.new_metadata {
            for item in &registered.metadata {
                if let (Some(id), Some(metadata)) = (item.id, &item.metadata) {
                    self.metadata.insert(id.id, metadata.clone());
                }
            }
        }
        let Some(task_update) = &update.task_update else {
            return;
        };
        self.dropped_events = self
            .dropped_events
            .saturating_add(task_update.dropped_events);
        let mut stats = task_update.stats_update.clone();
        for task in &task_update.new_tasks {
            let Some(span_id) = task.id.map(|id| id.id) else {
                continue;
            };
            let Some(stats_proto) = stats.remove(&span_id) else {
                continue;
            };
            if let Some(snapshot) = TaskSnapshot::new(span_id, task, &stats_proto, &self.metadata) {
                self.tasks.insert(span_id, snapshot);
            }
        }
        for (span_id, stats_proto) in stats {
            if let Some(task) = self.tasks.get_mut(&span_id) {
                task.stats = TaskStats::from_proto(&stats_proto);
            }
        }
    }

    fn render(&self) -> String {
        let now = self.now.unwrap_or_else(SystemTime::now);
        let mut rows: Vec<ViewRow> = self
            .tasks
            .values()
            .map(|task| ViewRow::new(task, now))
            .collect();
        rows.sort_by(|left, right| {
            right
                .total
                .cmp(&left.total)
                .then_with(|| left.id.cmp(&right.id))
        });

        let running = rows
            .iter()
            .filter(|row| row.state == TaskState::Running)
            .count();
        let idle = rows
            .iter()
            .filter(|row| row.state == TaskState::Idle)
            .count();

        let mut widths = HEADERS.map(str::len);
        for row in &rows {
            for (index, cell) in row.cells.iter().enumerate() {
                widths[index] = widths[index].max(cell.chars().count());
            }
        }

        let mut out = String::new();
        let _ = writeln!(
            out,
            "Tasks ({})  Running ({running})  Idle ({idle})",
            rows.len()
        );
        if self.dropped_events > 0 {
            let _ = writeln!(
                out,
                "Warning: {} task events were dropped",
                self.dropped_events
            );
        }
        let _ = writeln!(out);
        write_row(&mut out, &HEADERS.map(str::to_owned), &widths);
        let separators: [String; 12] =
            std::array::from_fn(|index| "-".repeat(widths[index].max(1)));
        write_row(&mut out, &separators, &widths);
        for row in &rows {
            write_row(&mut out, &row.cells, &widths);
        }
        out
    }
}

struct ViewRow {
    id: u64,
    state: TaskState,
    total: Duration,
    cells: [String; 12],
}

impl ViewRow {
    fn new(task: &TaskSnapshot, now: SystemTime) -> Self {
        let state = task.stats.state();
        let total = task.stats.total(now);
        let fields = task
            .fields
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join(" ");
        let cells = [
            String::new(),
            task.task_id.unwrap_or(task.span_id).to_string(),
            state.label().to_owned(),
            task.name.clone().unwrap_or_default(),
            format_duration(total),
            format_duration(task.stats.busy(now)),
            format_duration(task.stats.scheduled(now)),
            format_duration(task.stats.idle(now)),
            task.stats.polls.to_string(),
            task.kind.clone(),
            task.location.clone(),
            fields,
        ];
        Self {
            id: task.task_id.unwrap_or(task.span_id),
            state,
            total,
            cells,
        }
    }
}

fn write_row(out: &mut String, cells: &[String; 12], widths: &[usize; 12]) {
    for (index, cell) in cells.iter().enumerate() {
        if index > 0 {
            out.push_str("  ");
        }
        if index == cells.len() - 1 {
            out.push_str(cell);
            break;
        }
        let width = widths[index];
        if RIGHT_ALIGNED[index] {
            let _ = write!(out, "{cell:>width$}");
        } else {
            let _ = write!(out, "{cell:<width$}");
        }
    }
    out.push('\n');
}

impl TaskSnapshot {
    fn new(
        span_id: u64,
        task: &tasks::Task,
        stats: &tasks::Stats,
        metadata: &HashMap<u64, Metadata>,
    ) -> Option<Self> {
        let metadata_id = task.metadata.map(|id| id.id)?;
        let metadata = metadata.get(&metadata_id)?;
        let mut name = None;
        let mut task_id = None;
        let mut kind = match tasks::task::Kind::try_from(task.kind) {
            Ok(tasks::task::Kind::Spawn) => "task".to_owned(),
            Ok(tasks::task::Kind::Blocking) => "blocking".to_owned(),
            Err(_) => String::new(),
        };
        let mut fields = Vec::new();
        for field in &task.fields {
            let Some(field_name) = resolve_field_name(field, metadata) else {
                continue;
            };
            let Some(value) = field_value_string(field) else {
                continue;
            };
            if value.is_empty() {
                continue;
            }
            match field_name.as_str() {
                "task.name" => name = Some(value),
                "task.id" => task_id = value.parse::<u64>().ok(),
                "kind" => kind = value,
                _ => fields.push((field_name, value)),
            }
        }
        fields.push(("target".to_owned(), metadata.target.clone()));
        fields.sort_by(|left, right| field_order(&left.0, &right.0));
        Some(Self {
            span_id,
            task_id: task_id.or(Some(span_id)),
            name,
            kind,
            location: format_location(task.location.as_ref()),
            fields,
            stats: TaskStats::from_proto(stats),
        })
    }
}

impl TaskStats {
    fn from_proto(stats: &tasks::Stats) -> Self {
        let poll_stats = stats.poll_stats.as_ref();
        Self {
            created_at: stats.created_at.as_ref().and_then(timestamp_to_system_time),
            dropped_at: stats.dropped_at.as_ref().and_then(timestamp_to_system_time),
            polls: poll_stats.map(|stats| stats.polls).unwrap_or(0),
            busy: poll_stats
                .and_then(|stats| stats.busy_time.as_ref())
                .map(duration_from_proto)
                .unwrap_or_default(),
            scheduled: stats
                .scheduled_time
                .as_ref()
                .map(duration_from_proto)
                .unwrap_or_default(),
            last_poll_started: poll_stats
                .and_then(|stats| stats.last_poll_started.as_ref())
                .and_then(timestamp_to_system_time),
            last_poll_ended: poll_stats
                .and_then(|stats| stats.last_poll_ended.as_ref())
                .and_then(timestamp_to_system_time),
            last_wake: stats.last_wake.as_ref().and_then(timestamp_to_system_time),
        }
    }

    fn is_running(&self) -> bool {
        self.last_poll_started > self.last_poll_ended
    }

    fn is_scheduled(&self) -> bool {
        self.last_wake > self.last_poll_started
    }

    fn state(&self) -> TaskState {
        if self.dropped_at.is_some() {
            TaskState::Completed
        } else if self.is_running() {
            TaskState::Running
        } else if self.is_scheduled() {
            TaskState::Scheduled
        } else {
            TaskState::Idle
        }
    }

    fn total(&self, now: SystemTime) -> Duration {
        if let Some(dropped_at) = self.dropped_at {
            dropped_at
                .duration_since(self.created_at.unwrap_or(dropped_at))
                .unwrap_or_default()
        } else {
            now.duration_since(self.created_at.unwrap_or(now))
                .unwrap_or_default()
        }
    }

    fn busy(&self, now: SystemTime) -> Duration {
        if self.is_running()
            && let Some(started) = self.last_poll_started
        {
            self.busy + now.duration_since(started).unwrap_or_default()
        } else {
            self.busy
        }
    }

    fn scheduled(&self, now: SystemTime) -> Duration {
        if self.is_scheduled()
            && let Some(wake) = self.last_wake
        {
            self.scheduled + now.duration_since(wake).unwrap_or_default()
        } else {
            self.scheduled
        }
    }

    fn idle(&self, now: SystemTime) -> Duration {
        self.total(now)
            .checked_sub(self.busy(now) + self.scheduled(now))
            .unwrap_or_default()
    }
}

fn resolve_field_name(field: &Field, metadata: &Metadata) -> Option<String> {
    match field.name.as_ref()? {
        console_api::field::Name::StrName(name) => Some(name.clone()),
        console_api::field::Name::NameIdx(index) => {
            metadata.field_names.get(*index as usize).cloned()
        }
    }
}

fn field_value_string(field: &Field) -> Option<String> {
    Some(match field.value.as_ref()? {
        console_api::field::Value::BoolVal(value) => value.to_string(),
        console_api::field::Value::StrVal(value) => value.clone(),
        console_api::field::Value::U64Val(value) => value.to_string(),
        console_api::field::Value::I64Val(value) => value.to_string(),
        console_api::field::Value::DebugVal(value) => value.clone(),
    })
}

fn field_order(left: &str, right: &str) -> Ordering {
    match (left, right) {
        ("task.name", "task.name") => Ordering::Equal,
        ("task.name", _) => Ordering::Less,
        (_, "task.name") => Ordering::Greater,
        ("spawn.location", "spawn.location") => Ordering::Equal,
        ("spawn.location", _) => Ordering::Greater,
        (_, "spawn.location") => Ordering::Less,
        _ => left.cmp(right),
    }
}

fn format_location(location: Option<&Location>) -> String {
    let Some(location) = location else {
        return "<unknown location>".to_owned();
    };
    let mut out = match (&location.module_path, &location.file) {
        (Some(module_path), _) if !module_path.is_empty() => module_path.clone(),
        (_, Some(file)) if !file.is_empty() => truncate_registry_path(file),
        _ => return "<unknown location>".to_owned(),
    };
    if let Some(line) = location.line {
        let _ = write!(out, ":{line}");
        if let Some(column) = location.column {
            let _ = write!(out, ":{column}");
        }
    }
    out
}

fn truncate_registry_path(path: &str) -> String {
    for marker in ["/.cargo/registry/src/", "\\.cargo\\registry\\src\\"] {
        if let Some(index) = path.find(marker) {
            let rest = &path[index + marker.len()..];
            let rest = rest
                .split_once(['/', '\\'])
                .map(|(_, rest)| rest)
                .unwrap_or(rest);
            let separator = if marker.contains('\\') { "\\" } else { "/" };
            return format!("<cargo>{separator}{rest}");
        }
    }
    for marker in ["/.cargo/git/checkouts/", "\\.cargo\\git\\checkouts\\"] {
        if let Some(index) = path.find(marker) {
            let rest = &path[index + marker.len()..];
            let separator = if marker.contains('\\') { "\\" } else { "/" };
            return format!("<cargo>{separator}{rest}");
        }
    }
    path.to_owned()
}

fn format_duration(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs >= 60 * 60 * 24 * 100 {
        format!("{}d", secs / (60 * 60 * 24))
    } else if secs >= 60 * 60 * 24 {
        format!(
            "{}d{:02}h",
            secs / (60 * 60 * 24),
            (secs % (60 * 60 * 24)) / 3600
        )
    } else if secs >= 60 * 60 {
        format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{duration:.0?}")
    }
}

fn timestamp_to_system_time(timestamp: &prost_types::Timestamp) -> Option<SystemTime> {
    let seconds = u64::try_from(timestamp.seconds).ok()?;
    let nanos = u32::try_from(timestamp.nanos).ok()?;
    UNIX_EPOCH.checked_add(Duration::from_secs(seconds) + Duration::from_nanos(u64::from(nanos)))
}

fn duration_from_proto(duration: &prost_types::Duration) -> Duration {
    let seconds = u64::try_from(duration.seconds).unwrap_or(0);
    let nanos = u32::try_from(duration.nanos).unwrap_or(0);
    Duration::from_secs(seconds) + Duration::from_nanos(u64::from(nanos))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_match_the_console_view_units() {
        assert_eq!(format_duration(Duration::from_nanos(500)), "500ns");
        assert_eq!(format_duration(Duration::from_micros(12)), "12µs");
        assert_eq!(format_duration(Duration::from_millis(5)), "5ms");
        assert_eq!(format_duration(Duration::from_secs(5)), "5s");
        assert_eq!(format_duration(Duration::from_secs(65)), "1m05s");
        assert_eq!(format_duration(Duration::from_secs(3665)), "1h01m");
        assert_eq!(format_duration(Duration::from_secs(90000)), "1d01h");
    }

    #[test]
    fn location_prefers_module_path_and_truncates_registry_paths() {
        let location = Location {
            file: Some("/home/user/.cargo/registry/src/abc123/tokio-1.0/src/lib.rs".to_owned()),
            module_path: None,
            line: Some(10),
            column: Some(4),
        };
        assert_eq!(
            format_location(Some(&location)),
            "<cargo>/tokio-1.0/src/lib.rs:10:4"
        );
        let location = Location {
            module_path: Some("my_service::worker".to_owned()),
            line: Some(3),
            ..Default::default()
        };
        assert_eq!(format_location(Some(&location)), "my_service::worker:3");
        assert_eq!(format_location(None), "<unknown location>");
    }
}
