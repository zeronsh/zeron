use std::sync::Arc;

pub use zeron_proto::{FolderEntry, FolderListing, RepoRef, WorktreeSpec};

pub mod capability {
    pub const MESSAGE_QUEUE_V1: &str = "message-queue-v1";
    pub const MESSAGE_QUEUE_ACTIONS_V1: &str = "message-queue-actions-v1";
    pub const MESSAGE_QUEUE_ATTACHMENTS_V1: &str = "message-queue-attachments-v1";
    pub const MESSAGE_QUEUE_CLEAN_ATTACHMENT_TEXT_V1: &str =
        "message-queue-clean-attachment-text-v1";
    pub const MESSAGE_QUEUE_EDIT_LEASE_V1: &str = "message-queue-edit-lease-v1";
    pub const COMPOSER_REFERENCES_V1: &str = zeron_proto::capabilities::COMPOSER_REFERENCES_V1;
    pub const PROJECTLESS_SCRATCH_V1: &str = zeron_proto::capabilities::PROJECTLESS_SCRATCH_V1;
    pub const PROVIDER_SWITCH_V1: &str = zeron_proto::capabilities::PROVIDER_SWITCH_V1;

    pub const ATTACHMENT_STORE_V1: &str = zeron_proto::capabilities::ATTACHMENT_STORE_V1;

    pub const ALL_QUEUE: &[&str] = &[
        MESSAGE_QUEUE_V1,
        MESSAGE_QUEUE_ACTIONS_V1,
        MESSAGE_QUEUE_ATTACHMENTS_V1,
        MESSAGE_QUEUE_CLEAN_ATTACHMENT_TEXT_V1,
        MESSAGE_QUEUE_EDIT_LEASE_V1,
    ];
}

pub const QUEUED_ATTACHMENTS_MIN: (u64, u64, u64) = (0, 2, 12);

pub type ProgressFn = Arc<dyn Fn(f64) + Send + Sync>;

pub mod methods {
    pub use zeron_rpc::methods::*;
}
