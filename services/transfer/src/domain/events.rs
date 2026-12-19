//! Transfer event stream configuration.

use payments_shared::events::transfer as transfer_events;

/// The TRANSFER stream configuration.
pub fn stream_config(replicas: usize) -> async_nats::jetstream::stream::Config {
    async_nats::jetstream::stream::Config {
        name: transfer_events::STREAM.to_owned(),
        subjects: vec![transfer_events::subject(">")],
        storage: async_nats::jetstream::stream::StorageType::File,
        num_replicas: replicas,
        max_age: std::time::Duration::from_secs(30 * 24 * 60 * 60),
        duplicate_window: std::time::Duration::from_secs(10 * 60),
        ..Default::default()
    }
}
