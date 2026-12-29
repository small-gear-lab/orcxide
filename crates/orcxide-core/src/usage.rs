//! What each workspace takes up: the ports its programs listen on, their processes, and the room on disk.
//!
//! A process belongs to the workspace its working directory is in. Only Linux is read.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};

/// The unit of the times in `/proc/<pid>/stat`: the same on every Linux.
pub const TICKS_PER_SECOND: u64 = 100;

/// What runs in one workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Running {
    pub ports: BTreeSet<u16>,
    /// Those ports with what listens on each, the lowest first.
    pub listeners: Vec<Listener>,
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

/// The workspace a command line names: the longest path of one that stands in it as a whole.
fn named_in<'a>(workspaces: &'a [PathBuf], command: &str) -> Option<&'a PathBuf> {
    let ends = |rest: &str| {
        let after = rest.chars().next();
        after.is_none_or(|c| c == '/' || c == '"' || c == '\'' || c.is_whitespace())
    };
    workspaces
        .iter()
        .filter(|w| w.components().count() > 1)
        .filter(|w| {
            w.to_str().is_some_and(|path| {
                command
                    .match_indices(path)
                    .any(|(at, _)| ends(&command[at + path.len()..]))
            })
        })
        .max_by_key(|w| w.as_os_str().len())
}

fn command_of(process: &Path) -> String {
    fs::read(process.join("cmdline"))
        .map_or_default(|words| String::from_utf8_lossy(&words).replace('\0', " "))
}

/// A port that something listens on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listener {
    pub port: u16,
    /// Where it is reached from this machine: `localhost` for one that listens everywhere.
    pub host: String,
    /// Absent when the process is one of another user.
    pub pid: Option<u32>,
    /// The name of its program; empty when it is not known.
    pub process: String,
}

impl Listener {
    /// The port with its host, as it is copied and opened.
    #[must_use]
    pub fn address(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// The host of an address as `/proc/net/tcp` writes it: words of 32 bits, each in the order of the machine.
fn host_of(written: &str) -> Option<String> {
    let bytes: Vec<u8> = written
        .as_bytes()
        .chunks(8)
        .map(|word| {
            let word = std::str::from_utf8(word).ok()?;
            Some(u32::from_str_radix(word, 16).ok()?.to_ne_bytes())
        })
        .collect::<Option<Vec<_>>>()?
        .concat();
    let address = match bytes.len() {
        4 => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(bytes).ok()?)),
        16 => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(bytes).ok()?)).to_canonical(),
        _ => return None,
    };
    Some(if address.is_unspecified() {
        "localhost".to_owned()
    } else {
        address.to_string()
    })
}

/// The sockets that listen, by inode, from the text of `/proc/net/tcp` or `tcp6`: their port and host.
pub fn listening(table: &str) -> impl Iterator<Item = (u64, u16, String)> + '_ {
    table.lines().skip(1).filter_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        // 0A is the listening state.
        if *fields.get(3)? != "0A" {
            return None;
        }
        let (host, port) = fields.get(1)?.rsplit_once(':')?;
        Some((
            fields.get(9)?.parse().ok()?,
            u16::from_str_radix(port, 16).ok()?,
            host_of(host)?,
        ))
    })
}

fn sockets() -> HashMap<u64, (u16, String)> {
    ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|table| fs::read_to_string(table).ok())
        .flat_map(|table| {
            listening(&table)
                .map(|(inode, port, host)| (inode, (port, host)))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The inodes of the sockets a process holds.
fn held_by(process: &Path) -> Vec<u64> {
    let Ok(files) = fs::read_dir(process.join("fd")) else {
        return Vec::new();
    };
    files
        .flatten()
        .filter_map(|file| {
            let link = fs::read_link(file.path()).ok()?;
            let inode = link.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?;
            inode.parse::<u64>().ok()
        })
        .collect()
}

fn name_of(process: &Path) -> String {
    fs::read_to_string(process.join("comm"))
        .map_or_default(|name| name.trim().chars().filter(|c| !c.is_control()).collect())
}

/// Each port once, held by the process with the lowest number: a server comes before the workers it forks.
fn tidy(listeners: &mut Vec<Listener>) {
    listeners.sort_by_key(|l| (l.port, l.pid.is_none(), l.pid));
    listeners.dedup_by_key(|l| l.port);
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

/// The session of a process, as in `/proc/<pid>/stat`: that of the shell of a terminal holds what runs in it.
fn session_of(process: &Path) -> Option<u32> {
    let stat = fs::read_to_string(process.join("stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(3)?.parse().ok()
}

/// What some processes take: resident memory, and the processor time of each so far, in ticks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Load {
    pub memory: u64,
    pub ticks: HashMap<u32, u64>,
}

impl Load {
    fn add(&mut self, pid: u32, process: &Path) {
        self.memory += memory_of(process);
        self.ticks.insert(pid, ticks_of(process));
    }

    /// The share of one processor taken since `before`, `elapsed` seconds ago, in percent.
    #[must_use]
    pub fn busy(&self, before: &Self, elapsed: f64) -> f64 {
        let spent: u64 = self
            .ticks
            .iter()
            .filter_map(|(pid, ticks)| Some(ticks.saturating_sub(*before.ticks.get(pid)?)))
            .sum();
        #[allow(clippy::cast_precision_loss)]
        let seconds = spent as f64 / TICKS_PER_SECOND as f64;
        if elapsed > 0.0 {
            seconds * 100.0 / elapsed
        } else {
            0.0
        }
    }
}

/// What each terminal takes, by its first process: that of every process of its session.
#[must_use]
pub fn terminal_loads(leaders: &[u32]) -> HashMap<u32, Load> {
    let wanted: HashSet<u32> = leaders.iter().copied().collect();
    let mut found: HashMap<u32, Load> = HashMap::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let process = entry.path();
        let pid = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok());
        let leader = session_of(&process).filter(|leader| wanted.contains(leader));
        if let (Some(pid), Some(leader)) = (pid, leader) {
            found.entry(leader).or_default().add(pid, &process);
        }
    }
    found
}

/// What one process takes.
#[must_use]
pub fn process_load(pid: u32) -> Load {
    let mut load = Load::default();
    load.add(pid, &Path::new("/proc").join(pid.to_string()));
    load
}

/// The process that started the process `pid`.
#[must_use]
pub fn parent_of(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// The memory of the machine, in bytes; 0 when it cannot be told.
#[must_use]
pub fn machine_memory() -> u64 {
    fs::read_to_string("/proc/meminfo")
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .map_or(0, |kilobytes| kilobytes * 1024)
}

/// What runs in the workspaces, and the ports that are listened on outside of them.
#[derive(Debug, Clone, Default)]
pub struct Seen {
    pub running: HashMap<PathBuf, Running>,
    pub external: Vec<Listener>,
    /// The processes that are of a workspace by their command line and not by their directory.
    pub by_command: HashSet<u32>,
}

/// What runs in each of the workspaces now. Processes of other users cannot be read and are left out.
#[must_use]
pub fn running(workspaces: &[PathBuf]) -> HashMap<PathBuf, Running> {
    scan(workspaces).running
}

/// [`running`], and the ports of everything else.
#[must_use]
pub fn scan(workspaces: &[PathBuf]) -> Seen {
    let sockets = sockets();
    let mut found = Seen::default();
    let mut claimed = HashSet::new();
    let mut outside = Vec::new();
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
        let workspace = fs::read_link(process.join("cwd"))
            .ok()
            .and_then(|cwd| holder(workspaces, &cwd));
        let held: Vec<(u64, u16, String)> = held_by(&process)
            .into_iter()
            .filter_map(|inode| {
                let (port, host) = sockets.get(&inode)?;
                Some((inode, *port, host.clone()))
            })
            .collect();
        let listener = |(_, port, host): &(u64, u16, String)| Listener {
            port: *port,
            host: host.clone(),
            pid: Some(pid),
            process: name_of(&process),
        };
        let Some(workspace) = workspace else {
            // A server that was started elsewhere with the workspace on its command line is the workspace's, as in Orca.
            let by_command = (!held.is_empty())
                .then(|| named_in(workspaces, &command_of(&process)))
                .flatten();
            if let Some(workspace) = by_command {
                let running = found.running.entry(workspace.clone()).or_default();
                claimed.extend(held.iter().map(|one| one.0));
                running.ports.extend(held.iter().map(|one| one.1));
                running.listeners.extend(held.iter().map(listener));
                found.by_command.insert(pid);
            } else {
                outside.extend(held.iter().map(|one| (one.0, listener(one))));
            }
            continue;
        };
        let running = found.running.entry(workspace.clone()).or_default();
        running.processes += 1;
        running.memory += memory_of(&process);
        running.ticks.insert(pid, ticks_of(&process));
        claimed.extend(held.iter().map(|one| one.0));
        running.ports.extend(held.iter().map(|one| one.1));
        running.listeners.extend(held.iter().map(listener));
    }
    found
        .running
        .values_mut()
        .for_each(|r| tidy(&mut r.listeners));
    // A socket that a workspace shares with a process outside is the workspace's.
    found.external = outside
        .into_iter()
        .filter_map(|(inode, listener)| claimed.insert(inode).then_some(listener))
        .collect();
    found.external.extend(
        sockets
            .iter()
            .filter(|(inode, _)| !claimed.contains(inode))
            .map(|(_, (port, host))| Listener {
                port: *port,
                host: host.clone(),
                pid: None,
                process: String::new(),
            }),
    );
    tidy(&mut found.external);
    found
}

/// Why a process was not stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Nothing listens there any more.
    Gone,
    /// The process is not one of the workspace.
    NotOwned,
    Failed(String),
}

/// Ask the process `pid`, which listens on `port` for `workspace`, to end (`SIGTERM`).
///
/// It is looked at again here, after a handle on it was taken: a process that took over its number since is not
/// signalled.
///
/// # Errors
///
/// When it no longer listens there, does not run in the workspace, is this process, or cannot be signalled.
pub fn stop_listener(
    workspaces: &[PathBuf],
    workspace: &Path,
    pid: u32,
    port: u16,
) -> Result<(), Refused> {
    let named = i32::try_from(pid)
        .ok()
        .filter(|_| pid != std::process::id())
        .and_then(Pid::from_raw)
        .ok_or(Refused::NotOwned)?;
    let handle = pidfd_open(named, PidfdFlags::empty()).map_err(|_| Refused::Gone)?;
    let process = PathBuf::from(format!("/proc/{pid}"));
    let cwd = fs::read_link(process.join("cwd")).map_err(|_| Refused::NotOwned)?;
    let command = command_of(&process);
    let owner = holder(workspaces, &cwd).or_else(|| named_in(workspaces, &command));
    if owner.map(PathBuf::as_path) != Some(workspace) {
        return Err(Refused::NotOwned);
    }
    let sockets = sockets();
    if !held_by(&process)
        .iter()
        .any(|inode| sockets.get(inode).is_some_and(|(at, _)| *at == port))
    {
        return Err(Refused::Gone);
    }
    pidfd_send_signal(&handle, Signal::TERM).map_err(|error| Refused::Failed(error.to_string()))
}

/// What is at `path` and under it, counting each file with several names once over all calls with the same `seen`.
fn taken(path: PathBuf, without: &[PathBuf], seen: &mut HashSet<(u64, u64)>) -> u64 {
    let mut total = 0;
    let mut left = vec![path];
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

/// The bytes a directory takes on disk. Links are not followed, a file with several names counts once, and the
/// directories in `without` (workspaces of their own) are left out.
#[must_use]
pub fn disk_use(directory: &Path, without: &[PathBuf]) -> u64 {
    taken(directory.to_owned(), without, &mut HashSet::new())
}

/// A file or folder at the top of a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub bytes: u64,
    pub folder: bool,
}

/// The bytes of a directory, counted as [`disk_use`] does, and of each thing at its top, the largest first.
#[must_use]
pub fn disk_breakdown(directory: &Path, without: &[PathBuf]) -> (u64, Vec<Entry>) {
    let mut seen = HashSet::new();
    let own = directory.symlink_metadata().map_or(0, |m| m.blocks() * 512);
    let mut entries: Vec<Entry> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| !without.contains(&entry.path()))
        .map(|entry| Entry {
            name: entry.file_name().to_string_lossy().into_owned(),
            folder: entry.file_type().is_ok_and(|kind| kind.is_dir()),
            bytes: taken(entry.path(), without, &mut seen),
        })
        .collect();
    entries.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    let total = own + entries.iter().map(|entry| entry.bytes).sum::<u64>();
    (total, entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listening_sockets_are_read() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 42 1\n   1: 0100007F:0BB9 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 43 1\n";
        let found: Vec<_> = listening(table).collect();
        assert_eq!(found, [(42, 3000, "127.0.0.1".to_owned())]);
        assert_eq!(host_of("00000000").as_deref(), Some("localhost"));
        assert_eq!(
            host_of("00000000000000000000000001000000").as_deref(),
            Some("::1")
        );
        let v6 = Listener {
            port: 80,
            host: "::1".to_owned(),
            pid: None,
            process: String::new(),
        };
        assert_eq!(v6.address(), "[::1]:80");
    }

    #[test]
    fn a_command_line_names_a_workspace_as_a_whole() {
        let workspaces = [PathBuf::from("/r"), PathBuf::from("/r/.w/a")];
        let of = |command| named_in(&workspaces, command);
        assert_eq!(of("node /r/.w/a/server.js"), Some(&workspaces[1]));
        assert_eq!(of("serve --dir=/r"), Some(&workspaces[0]));
        assert_eq!(of("node /rest/server.js"), None);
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
