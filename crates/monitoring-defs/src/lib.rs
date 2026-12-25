//! Port of the Go `monitoring/defs` package: metric names and descriptions.

pub const REQUESTS_TOTAL: &str = "requests_total";
pub const REQUESTS_TOTAL_DESC: &str =
    "A counter of the total number of HTTP requests imgproxy processed.";

pub const STATUS_CODES_TOTAL: &str = "status_codes_total";
pub const STATUS_CODES_TOTAL_DESC: &str = "A counter of the response status codes.";

pub const ERRORS_TOTAL: &str = "errors_total";
pub const ERRORS_TOTAL_DESC: &str = "A counter of the occurred errors separated by type.";

pub const REQUEST_DURATION_SECONDS: &str = "request_duration_seconds";
pub const REQUEST_DURATION_SECONDS_DESC: &str = "A histogram of the response latency.";

pub const REQUEST_SPAN_DURATION_SECONDS: &str = "request_span_duration_seconds";
pub const REQUEST_SPAN_DURATION_SECONDS_DESC: &str =
    "A histogram of the request spans duration separated by span name.";

pub const WORKERS: &str = "workers";
pub const WORKERS_DESC: &str = "A gauge of the number of running workers.";

pub const REQUESTS_IN_PROGRESS: &str = "requests_in_progress";
pub const REQUESTS_IN_PROGRESS_DESC: &str =
    "A gauge of the number of requests currently being in progress.";

pub const IMAGES_IN_PROGRESS: &str = "images_in_progress";
pub const IMAGES_IN_PROGRESS_DESC: &str =
    "A gauge of the number of images currently being in progress.";

pub const WORKERS_UTILIZATION: &str = "workers_utilization";
pub const WORKERS_UTILIZATION_DESC: &str = "A gauge of the workers utilization in percents.";

pub const VIPS_MEMORY_BYTES: &str = "vips_memory_bytes";
pub const VIPS_MEMORY_BYTES_DESC: &str = "A gauge of the vips tracked memory usage in bytes.";

pub const VIPS_MAX_MEMORY_BYTES: &str = "vips_max_memory_bytes";
pub const VIPS_MAX_MEMORY_BYTES_DESC: &str =
    "A gauge of the max vips tracked memory usage in bytes.";

pub const VIPS_ALLOCS: &str = "vips_allocs";
pub const VIPS_ALLOCS_DESC: &str = "A gauge of the number of active vips allocations.";

pub const PROCESS_RESIDENT_MEMORY_BYTES: &str = "process_resident_memory_bytes";
pub const PROCESS_RESIDENT_MEMORY_BYTES_DESC: &str = "Resident memory size in bytes.";

pub const PROCESS_VIRTUAL_MEMORY_BYTES: &str = "process_virtual_memory_bytes";
pub const PROCESS_VIRTUAL_MEMORY_BYTES_DESC: &str = "Virtual memory size in bytes.";

pub const GO_MEMSTATS_SYS_BYTES: &str = "go_memstats_sys_bytes";
pub const GO_MEMSTATS_SYS_BYTES_DESC: &str = "Number of bytes obtained from system.";

pub const GO_MEMSTATS_HEAP_IDLE_BYTES: &str = "go_memstats_heap_idle_bytes";
pub const GO_MEMSTATS_HEAP_IDLE_BYTES_DESC: &str = "Number of heap bytes waiting to be used.";

pub const GO_MEMSTATS_HEAP_INUSE_BYTES: &str = "go_memstats_heap_inuse_bytes";
pub const GO_MEMSTATS_HEAP_INUSE_BYTES_DESC: &str = "Number of heap bytes that are in use.";

pub const GO_GOROUTINES: &str = "go_goroutines";
pub const GO_GOROUTINES_DESC: &str = "Number of goroutines that currently exist.";

pub const GO_THREADS: &str = "go_threads";
pub const GO_THREADS_DESC: &str = "Number of OS threads created.";
