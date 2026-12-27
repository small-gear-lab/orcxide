//! What runs in a terminal besides an idle shell, as the process table of this machine says it.

/// What closing a terminal would stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Running {
    /// Only a shell that waits for a command, or nothing at all.
    Nothing,
    /// A program, by its name.
    Program(String),
    /// It cannot be told, as when the process was not named.
    Unknown,
}

/// Names of shells, as the process table has them.
const SHELLS: [&str; 12] = [
    "sh", "bash", "zsh", "fish", "dash", "ash", "ksh", "mksh", "tcsh", "csh", "nu", "elvish",
];

/// What runs in the terminal whose first process is `root`: the job in front, as the terminal driver tells it.
/// Jobs in the background are not counted: a shell may keep helpers of its own there.
#[cfg(target_os = "linux")]
#[must_use]
pub fn running(root: u32) -> Running {
    let Some(first) = Process::read(root) else {
        return Running::Nothing;
    };
    let front = u32::try_from(first.front).unwrap_or(first.group);
    let mut members: Vec<Process> = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter_map(Process::read)
        .filter(|p| p.group == front && p.id != root && !p.ended)
        .collect();
    members.sort_by_key(|p| p.id);
    // In a script without job control, what it runs is in the group of the script itself.
    if front == first.group && members.is_empty() {
        members.push(first);
    }
    members
        .iter()
        .find(|p| !SHELLS.contains(&p.name.as_str()))
        .or_else(|| members.iter().find(|p| !waits(p.id)))
        .map_or(Running::Nothing, |p| Running::Program(p.name.clone()))
}

/// Not told on this platform.
#[cfg(not(target_os = "linux"))]
#[must_use]
pub const fn running(_root: u32) -> Running {
    Running::Unknown
}

/// The arguments of each program of the job in front, the first process of the terminal among them when the job is
/// its own.
#[cfg(target_os = "linux")]
#[must_use]
pub fn foreground_programs(root: u32) -> Vec<Vec<String>> {
    let Some(first) = Process::read(root) else {
        return Vec::new();
    };
    let front = u32::try_from(first.front).unwrap_or(first.group);
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter_map(Process::read)
        .filter(|p| p.group == front && !p.ended)
        .filter_map(|p| words(p.id))
        .collect()
}

/// Not told on this platform.
#[cfg(not(target_os = "linux"))]
#[must_use]
pub const fn foreground_programs(_root: u32) -> Vec<Vec<String>> {
    Vec::new()
}

/// The arguments of the programs that may be reading what is typed into the terminal whose first process is `root`:
/// those of the job in front. None when a shell that takes commands leads that job: it is what reads, whatever it
/// left running beside itself.
#[cfg(target_os = "linux")]
#[must_use]
pub fn reading_programs(root: u32) -> Vec<Vec<String>> {
    let shell_reads = Process::read(root).is_some_and(|first| {
        u32::try_from(first.front).is_ok_and(|front| front == first.group)
            && SHELLS.contains(&first.name.as_str())
            && waits(root)
    });
    if shell_reads {
        Vec::new()
    } else {
        foreground_programs(root)
    }
}

/// Not told on this platform.
#[cfg(not(target_os = "linux"))]
#[must_use]
pub const fn reading_programs(_root: u32) -> Vec<Vec<String>> {
    Vec::new()
}

#[cfg(target_os = "linux")]
fn words(id: u32) -> Option<Vec<String>> {
    let line = std::fs::read(format!("/proc/{id}/cmdline")).ok()?;
    let words: Vec<String> = line
        .split(|&b| b == 0)
        .filter(|word| !word.is_empty())
        .map(|word| String::from_utf8_lossy(word).into_owned())
        .collect();
    (!words.is_empty()).then_some(words)
}

/// The arguments of the program in front on the terminal whose first process is `root`: the one that leads its job.
#[cfg(target_os = "linux")]
#[must_use]
pub fn foreground(root: u32) -> Option<Vec<String>> {
    words(u32::try_from(Process::read(root)?.front).ok()?)
}

/// Not told on this platform.
#[cfg(not(target_os = "linux"))]
#[must_use]
pub const fn foreground(_root: u32) -> Option<Vec<String>> {
    None
}

struct Process {
    id: u32,
    name: String,
    ended: bool,
    group: u32,
    /// The group in front on its terminal.
    front: i32,
}

impl Process {
    #[cfg(target_os = "linux")]
    fn read(id: u32) -> Option<Self> {
        Self::parse(
            id,
            &std::fs::read_to_string(format!("/proc/{id}/stat")).ok()?,
        )
    }

    /// Read `/proc/<id>/stat`: `id (name) state parent group session terminal front …`.
    fn parse(id: u32, stat: &str) -> Option<Self> {
        // The name may hold spaces and brackets itself.
        let (head, rest) = stat.rsplit_once(')')?;
        let (_, name) = head.split_once('(')?;
        let mut fields = rest.split_whitespace();
        let ended = matches!(fields.next()?, "Z" | "X");
        let group = fields.nth(1)?.parse().ok()?;
        let front = fields.nth(2)?.parse().ok()?;
        Some(Self {
            id,
            name: name.to_owned(),
            ended,
            group,
            front,
        })
    }
}

/// Whether a shell was started to take commands, rather than to run one or a script.
fn waits(id: u32) -> bool {
    let line = std::fs::read(format!("/proc/{id}/cmdline")).unwrap_or_default();
    let words = line
        .split(|&b| b == 0)
        .filter(|word| !word.is_empty())
        .map(String::from_utf8_lossy);
    takes_commands(words.skip(1))
}

/// The same from the arguments of the shell.
fn takes_commands(mut arguments: impl Iterator<Item = impl AsRef<str>>) -> bool {
    while let Some(argument) = arguments.next() {
        let argument = argument.as_ref();
        if matches!(argument, "--rcfile" | "--init-file" | "-o" | "+o") {
            arguments.next();
        } else if argument.starts_with("--") || argument.starts_with('+') {
        } else if !argument.starts_with('-') || argument.contains('c') {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_of_the_process_table_is_read() {
        let stat = "42 (a) b (c) S 1 43 44 34816 45 4194304 0";
        let process = Process::parse(42, stat).expect("read");
        assert_eq!(process.name, "a) b (c");
        assert_eq!((process.group, process.front), (43, 45));
        assert!(!process.ended);
    }

    #[test]
    fn a_shell_waits_unless_it_was_given_something_to_run() {
        for waiting in [&[][..], &["-l"], &["-i", "--noprofile"], &["--rcfile", "x"]] {
            assert!(takes_commands(waiting.iter()), "{waiting:?}");
        }
        for busy in [&["-c", "sleep 1"][..], &["-lc", "x"], &["script.sh"]] {
            assert!(!takes_commands(busy.iter()), "{busy:?}");
        }
    }
}
