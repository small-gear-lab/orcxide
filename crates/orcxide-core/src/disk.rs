use std::path::Path;

/// The bytes that are free on the disk of `path`, and all of it. None where that cannot be told.
#[must_use]
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let disk = rustix::fs::statvfs(path).ok()?;
    let bytes = |blocks: u64| blocks.saturating_mul(disk.f_frsize);
    Some((bytes(disk.f_bavail), bytes(disk.f_blocks)))
}
