//! What each workspace takes up: the ports its programs listen on, their processes, and the room on disk.
//!
//! A process belongs to the workspace its working directory is in. Only Linux is read.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

/// The unit of the times in `/proc/<pid>/stat`: the same on every Linux.
pub const TICKS_PER_SECOND: u64 = 100;

/// What runs in one workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Running {
    pub ports: BTreeSet<u16>,
    pub processes: usize,
    /// Resident memory, in bytes.
    pub memory: u64,
    /// Processor time of each process so far, in ticks; two readings tell how busy it is.
    pub ticks: HashMap<u32, u64>,
}

/// The workspace a directory is in: the innermost one, as a worktree can be inside another checkout.
fn holder<'a>(workspaces: &'a [PathBuf], directory: &Path) -> Option<&'a PathBuf> {
    workspaces
        .iter()
        .filter(|w| directory.starts_with(w))
        .max_by_key(|w| w.as_os_str().len())
}

/// The sockets that listen, by inode, from the text of `/proc/net/tcp` or `tcp6`.
fn listening(table: &str) -> impl Iterator<Item = (u64, u16)> + '_ {
    table.lines().skip(1).filter_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        // 0A is the listening state.
        if *fields.get(3)? != "0A" {
            return None;
        }
        let port = fields.get(1)?.rsplit_once(':')?.1;
        Some((
            fields.get(9)?.parse().ok()?,
            u16::from_str_radix(port, 16).ok()?,
        ))
    })
}

fn memory_of(process: &Path) -> u64 {
    let status = fs::read_to_string(process.join("status")).unwrap_or_default();
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .map_or(0, |kilobytes| kilobytes * 1024)
}

fn ticks_of(process: &Path) -> u64 {
    let stat = fs::read_to_string(process.join("stat")).unwrap_or_default();
    // The name of the program, in parentheses, may hold anything.
    let Some((_, rest)) = stat.rsplit_once(')') else {
        return 0;
    };
    // utime and stime, the 14th and 15th field; the 3rd is the first after the name.
    rest.split_whitespace()
        .skip(11)
        .take(2)
        .filter_map(|field| field.parse::<u64>().ok())
        .sum()
}

/// What runs in each of the workspaces now. Processes of other users cannot be read and are left out.
#[must_use]
pub fn running(workspaces: &[PathBuf]) -> HashMap<PathBuf, Running> {
    let ports: HashMap<u64, u16> = ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|table| fs::read_to_string(table).ok())
        .flat_map(|table| listening(&table).collect::<Vec<_>>())
        .collect();
    let mut found: HashMap<PathBuf, Running> = HashMap::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return found;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let process = entry.path();
        let Some(workspace) = fs::read_link(process.join("cwd"))
            .ok()
            .and_then(|cwd| holder(workspaces, &cwd))
        else {
            continue;
        };
        let running = found.entry(workspace.clone()).or_default();
        running.processes += 1;
        running.memory += memory_of(&process);
        running.ticks.insert(pid, ticks_of(&process));
        let Ok(files) = fs::read_dir(process.join("fd")) else {
            continue;
        };
        let inodes = files.flatten().filter_map(|file| {
            let link = fs::read_link(file.path()).ok()?;
            let inode = link.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?;
            inode.parse::<u64>().ok()
        });
        running
            .ports
            .extend(inodes.filter_map(|inode| ports.get(&inode)));
    }
    found
}

/// The bytes a directory takes on disk. Links are not followed, a file with several names counts once, and the
/// directories in `without` (workspaces of their own) are left out.
#[must_use]
pub fn disk_use(directory: &Path, without: &[PathBuf]) -> u64 {
    let mut seen = HashSet::new();
    let mut total = 0;
    let mut left = vec![directory.to_owned()];
    while let Some(path) = left.pop() {
        let Ok(metadata) = path.symlink_metadata() else {
            continue;
        };
        if metadata.nlink() > 1
            && !metadata.is_dir()
            && !seen.insert((metadata.dev(), metadata.ino()))
        {
            continue;
        }
        total += metadata.blocks() * 512;
        if metadata.is_dir()
            && let Ok(entries) = fs::read_dir(&path)
        {
            left.extend(
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| !without.contains(path)),
            );
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listening_sockets_are_read() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 42 1\n   1: 0100007F:0BB9 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 43 1\n";
        assert_eq!(listening(table).collect::<Vec<_>>(), [(42, 3000)]);
    }

    #[test]
    fn the_innermost_workspace_holds_a_directory() {
        let workspaces = [PathBuf::from("/r"), PathBuf::from("/r/.w/a")];
        assert_eq!(
            holder(&workspaces, Path::new("/r/.w/a/src")),
            Some(&workspaces[1])
        );
        assert_eq!(
            holder(&workspaces, Path::new("/r/src")),
            Some(&workspaces[0])
        );
        assert_eq!(holder(&workspaces, Path::new("/rr")), None);
    }
}
