//! Data access for the notification service's PostgreSQL tables.

pub mod notification;

pub use notification::{
    DeadLetter, InsertDeadLetterParams, InsertNotificationParams, MarkReplayedParams, Notification,
    Queries, insert_dead_letter, insert_notification, list_dead_letters, mark_replayed,
};
