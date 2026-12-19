pub const MSG_INLINE_MAX: usize = 256 * 1024;
pub const RETAIN_DAYS: u32 = 3;
pub const COMPACT_LOG_BYTES: usize = 8 * 1024 * 1024;
pub const SOFT_CEILING_BYTES: usize = 25 * 1024 * 1024;
pub const STREAM_COMMIT_MS: u64 = 120;
pub const DO_FLUSH_MS: u64 = 5_000;
pub const DOC_LRU_BYTE_BUDGET: usize = 80 * 1024 * 1024;
pub const TAIL_MESSAGE_COUNT: usize = 64;
pub const TERMINAL_OUTPUT_BATCH_MS: u64 = 4;
pub const COMMAND_DEFAULT_TTL_MS: i64 = 24 * 60 * 60 * 1000;
pub const CLOUD_COMMAND_TTL_MS: i64 = 7 * COMMAND_DEFAULT_TTL_MS;

pub fn command_ttl_ms(cloud_host: bool) -> i64 {
    if cloud_host {
        CLOUD_COMMAND_TTL_MS
    } else {
        COMMAND_DEFAULT_TTL_MS
    }
}
pub const SESSION_SCHEMA_VERSION: u32 = 1;
