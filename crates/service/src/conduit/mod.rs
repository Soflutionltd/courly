pub mod attachment;
// Not `aux`: Windows reserves that name, and a checkout there refuses any
// path that holds it.
pub mod auxiliary;
pub mod checkpoint_store;
pub mod consumer;
pub mod contacts;
pub mod containers;
pub mod engine;
pub mod engine_sync;
pub mod error_map;
pub mod factory;
pub mod gmail_signatures;
pub(crate) mod import;
mod mailbox_cards;
pub(crate) mod mailbox_signatures;
pub(crate) mod mailbox_sync;
#[cfg(target_os = "macos")]
mod network_path;
pub mod push_ingress;
pub mod reconcile;
pub mod resident;
pub mod server_filters;
pub mod server_search;
pub mod settings;
pub(crate) mod subscription_watch;
mod sync_health;
pub mod token_source;

pub use checkpoint_store::SqliteCheckpointStore;
pub use consumer::{
    ChangeStreamConsumer, ConduitConsumerStores, ConduitProviderKind, ConsumerDriveReport,
    ConsumerHook, ConsumerHookRegistry, ResidentFlushTelemetry, ResidentFlushTelemetrySnapshot,
};
pub use engine::ConduitSyncEngine;
pub use error_map::{account_error_to_action_error, account_error_to_operation_result};
pub use factory::{ConduitBuildError, build_account_factory};
pub use push_ingress::{PushIngress, PushIngressConfig, RoutingKey};
pub use resident::{ResidentEngine, hot_poll_interval_from_setting};
pub use token_source::DbWriteBackTokenSource;
