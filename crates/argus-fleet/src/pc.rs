//! What this PC is, and what it has left.

use std::path::Path;

use sysinfo::{Disks, MemoryRefreshKind, RefreshKind, System};

use crate::files::clean;
use crate::messages::Capacity;

/// Less free space than this, in MB, is a problem for a test.
const LITTLE: u64 = 2048;

/// Until this PC could be looked at.
pub(crate) const UNKNOWN: Capacity = Capacity {
    max_sessions: 1,
    active_sessions: 0,
    memory_mb: 0,
    available_memory_mb: 0,
    disk_free_mb: 0,
};

/// The name of the system, such as `Windows 11 Pro` or `Ubuntu 24.04`.
pub(crate) fn system() -> String {
    let parts = if cfg!(target_os = "linux") {
        [System::name(), System::os_version()]
    } else {
        [System::long_os_version(), None]
    };
    let name = parts.into_iter().flatten().collect::<Vec<_>>().join(" ");
    let name = clean(&name, 64);
    if name.is_empty() {
        "Unknown system".to_owned()
    } else {
        name
    }
}

/// What the PC could take on, and what doesn't work as it should.
pub(crate) fn capacity(folder: &Path) -> (Capacity, Vec<String>) {
    const MB: u64 = 1024 * 1024;
    let memory = RefreshKind::nothing().with_memory(MemoryRefreshKind::nothing().with_ram());
    let memory = System::new_with_specifics(memory);
    let disks = Disks::new_with_refreshed_list();
    // The disk with the longest path to the folder is the one where it is.
    let disks = disks
        .iter()
        .filter(|disk| folder.starts_with(disk.mount_point()));
    let disk = disks.max_by_key(|disk| disk.mount_point().as_os_str().len());
    let disk_free_mb = disk.map(|disk| disk.available_space() / MB);
    let conditions = if disk_free_mb.is_some_and(|free| free < LITTLE) {
        vec!["disk space is low".to_owned()]
    } else {
        Vec::new()
    };
    let memory_mb = memory.total_memory() / MB;
    let capacity = Capacity {
        memory_mb,
        available_memory_mb: memory_mb.min(memory.available_memory() / MB),
        disk_free_mb: disk_free_mb.unwrap_or_default(),
        ..UNKNOWN
    };
    (capacity, conditions)
}
