//! The Android SDK and what is asked of a device through `adb`.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35e, of `src/main/emulator/android/`:
//! `android-sdk-discovery.ts`, `adb-devices.ts`, `android-device-inventory.ts`, `android-input-commands.ts`,
//! `android-input-mapping.ts`, `android-app-control.ts`, `android-capability-operations.ts`, `android-open-url.ts`,
//! `android-permissions.ts`, `android-screenshot.ts`, `android-logcat.ts`, `android-avd-boot.ts` and
//! `android-adb-result.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::super::orca::Failure;

/// How long `adb` is given, unless said otherwise.
const ADB_TIME: Duration = Duration::from_mins(1);
const BOOT_TIME: Duration = Duration::from_mins(3);
const BOOT_POLL: Duration = Duration::from_secs(2);

pub fn error(message: impl Into<String>) -> Failure {
    Failure::new("emulator_error", message)
}

/// Where the tools of the SDK are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sdk {
    pub adb: PathBuf,
    /// The program that runs virtual devices; without it only connected ones can be used.
    pub emulator: Option<PathBuf>,
}

impl Sdk {
    /// The SDK of `configured`, when it has `adb`; else [`Self::discover`].
    pub fn configured(
        configured: &str,
        variable: impl Fn(&str) -> Option<OsString>,
    ) -> Option<Self> {
        let chosen = Some(Path::new(configured.trim())).filter(|at| !at.as_os_str().is_empty());
        chosen
            .and_then(Self::at)
            .or_else(|| Self::discover(variable))
    }

    /// The SDK in the folder `root`, if `adb` is in it.
    fn at(root: &Path) -> Option<Self> {
        let adb = root.join("platform-tools/adb");
        adb.is_file().then(|| Self {
            adb,
            emulator: Some(root.join("emulator/emulator")).filter(|path| path.is_file()),
        })
    }

    /// The SDK of `ANDROID_HOME`, `ANDROID_SDK_ROOT` or `~/Android/Sdk`, else the `adb` on `PATH`.
    pub fn discover(variable: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        let set = |name| variable(name).filter(|value| !value.is_empty());
        let usual = set("HOME").map(|home| PathBuf::from(home).join("Android/Sdk"));
        let roots = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
            .into_iter()
            .filter_map(|name| set(name).map(PathBuf::from))
            .chain(usual);
        let with_adb: Vec<Self> = roots.filter_map(|root| Self::at(&root)).collect();
        let full = with_adb.iter().find(|sdk| sdk.emulator.is_some());
        full.or_else(|| with_adb.first()).cloned().or_else(|| {
            let path = set("PATH")?;
            let adb = std::env::split_paths(&path)
                .map(|directory| directory.join("adb"))
                .find(|adb| adb.is_file())?;
            Some(Self {
                adb,
                emulator: None,
            })
        })
    }
}

/// What a program answered.
#[derive(Debug, Default)]
pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    /// What was printed, unless the program failed; `label` says what was being done.
    pub fn checked(self, label: &str) -> Result<String, Failure> {
        if self.ok {
            return Ok(self.stdout);
        }
        let said = if self.stderr.trim().is_empty() {
            self.stdout.trim()
        } else {
            self.stderr.trim()
        };
        let said = if said.is_empty() {
            "unknown error"
        } else {
            said
        };
        Err(error(format!("{label} failed: {said}")))
    }
}

/// What a program wrote, byte for byte.
pub struct Bytes {
    ok: bool,
    stdout: Vec<u8>,
    stderr: String,
}

impl Bytes {
    /// As [`Output::checked`].
    pub fn checked(self, label: &str) -> Result<Vec<u8>, Failure> {
        if self.ok {
            return Ok(self.stdout);
        }
        let failed = Output {
            ok: false,
            stdout: String::new(),
            stderr: self.stderr,
        };
        failed.checked(label).map(|_| Vec::new())
    }
}

/// Run a program and stop it when it takes longer than `time`.
pub fn run(program: &Path, arguments: &[&str], time: Duration) -> Result<Output, Failure> {
    let out = run_bytes(program, arguments, time)?;
    Ok(Output {
        ok: out.ok,
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: out.stderr,
    })
}

/// As [`run`], for what is not text.
pub fn run_bytes(program: &Path, arguments: &[&str], time: Duration) -> Result<Bytes, Failure> {
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|why| error(format!("{}: {why}", program.display())))?;
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let stdout = drain(child.stdout.take().map(|pipe| Box::new(pipe) as _));
    let stderr = drain(child.stderr.take().map(|pipe| Box::new(pipe) as _));
    let end = Instant::now() + time;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(Failure::runtime)? {
            break status;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Failure::new(
                "runtime_timeout",
                format!("{} did not answer in time.", program.display()),
            ));
        }
        thread::sleep(Duration::from_millis(20));
    };
    let read = |reader: thread::JoinHandle<Vec<u8>>| reader.join().unwrap_or_default();
    Ok(Bytes {
        ok: status.success(),
        stdout: read(stdout),
        stderr: String::from_utf8_lossy(&read(stderr)).into_owned(),
    })
}

/// One device that `adb devices -l` names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Device {
    pub serial: String,
    pub state: String,
    pub model: Option<String>,
}

impl Device {
    pub fn is_emulator(&self) -> bool {
        self.serial.starts_with("emulator-")
    }
}

pub fn parse_devices(text: &str) -> Vec<Device> {
    text.lines()
        .filter(|line| line.trim() != "List of devices attached" && !line.starts_with('*'))
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let serial = words.next()?.to_owned();
            let state = words.next().unwrap_or_default().to_owned();
            let model = words.find_map(|word| word.strip_prefix("model:").map(str::to_owned));
            Some(Device {
                serial,
                state,
                model,
            })
        })
        .collect()
}

/// The size of the screen that `wm size` prints.
pub fn parse_wm_size(text: &str) -> Option<(u32, u32)> {
    let after = |label: &str| {
        let found = text.lines().find_map(|l| l.trim().strip_prefix(label))?;
        let (width, height) = found.trim().split_once('x')?;
        Some((width.parse().ok()?, height.parse().ok()?))
    };
    after("Override size:").or_else(|| after("Physical size:"))
}

/// The size of the first display as it is turned now, of `dumpsys window displays`.
pub fn parse_display_size(text: &str) -> Option<(u32, u32)> {
    let display = text.split("mDisplayId=").skip(1).find(|part| {
        let id: String = part.chars().take_while(char::is_ascii_digit).collect();
        id == "0"
    })?;
    let found = display
        .split_whitespace()
        .find_map(|word| word.strip_prefix("cur="))?;
    let (width, height) = found.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

/// The pixel of a place given as a part, 0 to 1, of the screen.
pub fn pixel(part: f64, dimension: u32) -> u32 {
    let last = f64::from(dimension.saturating_sub(1));
    // Within the screen, so the number fits.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let pixel = (part * f64::from(dimension)).round().clamp(0.0, last) as u32;
    pixel
}

/// The key code of a hardware button.
pub fn button_code(name: &str) -> Option<u32> {
    Some(match name {
        "home" => 3,
        "back" => 4,
        "recents" | "app_switch" | "recent" | "overview" => 187,
        "power" | "lock" => 26,
        "volume_up" | "volup" => 24,
        "volume_down" | "voldown" => 25,
        _ => return None,
    })
}

/// The key code of a key of a keyboard, by its name or another name for it.
pub fn key_code(name: &str) -> Option<u32> {
    Some(match name.to_ascii_lowercase().as_str() {
        "backspace" => 67,
        "delete" | "del" => 112,
        "enter" | "return" => 66,
        "tab" => 61,
        "escape" | "esc" => 111,
        "space" => 62,
        "arrowup" | "up" => 19,
        "arrowdown" | "down" => 20,
        "arrowleft" | "left" => 21,
        "arrowright" | "right" => 22,
        "home" => 122,
        "end" => 123,
        "pageup" => 92,
        "pagedown" => 93,
        _ => return None,
    })
}

/// A word of a command of the shell of the device.
pub fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The devices of an SDK.
pub struct Adb<'a> {
    pub sdk: &'a Sdk,
}

impl Adb<'_> {
    pub fn adb(&self, arguments: &[&str], time: Duration) -> Result<Output, Failure> {
        run(&self.sdk.adb, arguments, time)
    }

    /// A command in the shell of the device `serial`.
    pub fn shell(&self, serial: &str, command: &[&str]) -> Result<Output, Failure> {
        let mut words = vec!["-s", serial, "shell"];
        words.extend_from_slice(command);
        self.adb(&words, ADB_TIME)
    }

    /// The devices that are ready.
    pub fn running(&self) -> Result<Vec<Device>, Failure> {
        let text = self
            .adb(&["devices", "-l"], ADB_TIME)?
            .checked("adb devices")?;
        let all = parse_devices(&text).into_iter();
        Ok(all.filter(|device| device.state == "device").collect())
    }

    /// The name of the virtual device that `serial` runs.
    pub fn avd_of(&self, serial: &str) -> Option<String> {
        let out = self
            .adb(&["-s", serial, "emu", "avd", "name"], ADB_TIME)
            .ok()?;
        let mut lines = out.stdout.lines().map(str::trim);
        let name = lines.find(|line| !line.is_empty() && *line != "OK")?;
        out.ok.then(|| name.to_owned())
    }

    /// The virtual devices that there are.
    pub fn avds(&self) -> Result<Vec<String>, Failure> {
        let Some(emulator) = &self.sdk.emulator else {
            return Ok(Vec::new());
        };
        let out = run(emulator, &["-list-avds"], ADB_TIME)?;
        Ok(out
            .stdout
            .lines()
            .map(str::trim)
            // The emulator prints notes of its own among the names.
            .filter(|line| !line.is_empty() && !line.contains([' ', '|']))
            .map(str::to_owned)
            .collect())
    }

    /// Connected devices, then the virtual devices that are off.
    pub fn devices(&self) -> Result<Vec<Value>, Failure> {
        let mut booted = Vec::new();
        let mut all = Vec::new();
        for device in self.running()? {
            let avd = (device.is_emulator())
                .then(|| self.avd_of(&device.serial))
                .flatten();
            booted.extend(avd.clone());
            let name = avd.or_else(|| device.model.clone());
            let kind = if device.is_emulator() {
                "emulator"
            } else {
                "device"
            };
            all.push(json!({
                "backend": "android",
                "id": device.serial,
                "name": name.unwrap_or_else(|| device.serial.clone()),
                "state": "booted",
                "detail": kind,
            }));
        }
        for avd in self.avds()? {
            if !booted.contains(&avd) {
                all.push(json!({"backend": "android", "id": avd, "name": avd,
                    "state": "shutdown", "detail": "avd"}));
            }
        }
        Ok(all)
    }

    /// The serial of a running device that `named` is the serial or the virtual device of.
    pub fn running_serial(&self, named: &str) -> Result<Option<String>, Failure> {
        let running = self.running()?;
        if running.iter().any(|device| device.serial == named) {
            return Ok(Some(named.to_owned()));
        }
        Ok(running
            .into_iter()
            .filter(Device::is_emulator)
            .find(|device| self.avd_of(&device.serial).as_deref() == Some(named))
            .map(|device| device.serial))
    }

    /// The serial of `named`, which is started first when it is a virtual device that is off.
    pub fn boot(&self, named: &str, gpu: Option<&str>, log: &Path) -> Result<String, Failure> {
        let mut serial = self.running_serial(named)?;
        let mut started = if serial.is_none() {
            let there = |avds: Vec<String>| avds.iter().any(|avd| avd == named);
            let emulator = self.sdk.emulator.as_ref();
            let emulator = emulator.filter(|_| self.avds().is_ok_and(there));
            let Some(emulator) = emulator else {
                return Err(Failure::new(
                    "emulator_device_not_found",
                    format!("There is no device or virtual device {named}."),
                ));
            };
            Some(start(emulator, named, gpu, log)?)
        } else {
            None
        };
        let end = Instant::now() + BOOT_TIME;
        loop {
            if let Some(serial) = &serial {
                let booted = self.shell(serial, &["getprop", "sys.boot_completed"])?;
                if booted.stdout.trim() == "1" {
                    return Ok(serial.clone());
                }
            } else {
                serial = self.running_serial(named)?;
            }
            if let Some(child) = &mut started
                && let Some(status) = child.try_wait().map_err(Failure::runtime)?
                && !status.success()
            {
                let said = fs::read_to_string(log).unwrap_or_default();
                let mut last: Vec<&str> = said.lines().rev().take(8).collect();
                last.reverse();
                return Err(Failure::new(
                    "emulator_helper_failed",
                    format!(
                        "The emulator of {named} stopped before it had booted: {}",
                        last.join("\n")
                    ),
                ));
            }
            if Instant::now() >= end {
                return Err(Failure::new(
                    "emulator_helper_failed",
                    format!("{named} did not finish booting in time."),
                ));
            }
            thread::sleep(BOOT_POLL);
        }
    }

    /// A command in the shell that needs the size of the screen as it is turned.
    pub fn screen(&self, serial: &str) -> Result<(u32, u32), Failure> {
        let out = self.shell(serial, &["dumpsys", "window", "displays"])?;
        parse_display_size(&out.stdout)
            .filter(|_| out.ok)
            .ok_or_else(|| error(format!("Could not read screen size for {serial}.")))
    }

    /// The accessibility tree of the screen.
    pub fn tree(&self, serial: &str) -> Result<Vec<super::ax::Node>, Failure> {
        const DUMP: &str = "/sdcard/window_dump.xml";
        let dumped = self.shell(serial, &["uiautomator", "dump", DUMP])?;
        // A failure can exit 0 and leave the earlier file as it was.
        let failed = format!("{}\n{}", dumped.stdout, dumped.stderr)
            .lines()
            .find(|line| line.trim_start().starts_with("ERROR:"))
            .map(str::to_owned);
        if let Some(failed) = failed {
            return Err(error(format!("uiautomator dump failed: {}", failed.trim())));
        }
        dumped.checked("uiautomator dump")?;
        let xml = self
            .shell(serial, &["cat", DUMP])?
            .checked("read ui dump")?;
        let size = self.shell(serial, &["wm", "size"]).ok();
        let size = size.and_then(|out| parse_wm_size(&out.stdout));
        super::ax::parse(&xml, size).map_err(error)
    }

    /// The screen as a PNG, straight from `screencap`.
    pub fn screen_png(&self, serial: &str) -> Result<Vec<u8>, Failure> {
        let words = ["-s", serial, "exec-out", "screencap", "-p"];
        run_bytes(&self.sdk.adb, &words, Duration::from_secs(30))?.checked("adb screencap")
    }

    /// A quarter turn from how the screen stands now.
    pub fn turn(&self, serial: &str, left: bool) -> Result<(), Failure> {
        let words = ["settings", "get", "system", "user_rotation"];
        let now = self.shell(serial, &words)?.checked("adb rotate")?;
        let now: u32 = now.trim().parse().unwrap_or(0);
        let next = (now + if left { 1 } else { 3 }) % 4;
        let put = |name: &str, value: &str| {
            let words = ["settings", "put", "system", name, value];
            self.shell(serial, &words)?.checked("adb rotate")
        };
        put("accelerometer_rotation", "0")?;
        put("user_rotation", &next.to_string()).map(drop)
    }

    /// Save the screen as a PNG at `to`.
    pub fn screenshot(&self, serial: &str, to: &Path) -> Result<(), Failure> {
        let on_device = format!(
            "/data/local/tmp/orcxide-screenshot-{}.png",
            std::process::id()
        );
        let file = to.to_string_lossy();
        let taken = self
            .shell(serial, &["screencap", "-p", &on_device])
            .and_then(|out| out.checked("adb screencap"))
            .and_then(|_| {
                let pulled = self.adb(&["-s", serial, "pull", &on_device, &file], ADB_TIME)?;
                pulled.checked("adb pull")
            });
        let _ = self.shell(serial, &["rm", "-f", &on_device]);
        taken.map(drop)
    }

    /// Start the app `package`: its `activity`, else the one of its launcher.
    pub fn launch(
        &self,
        serial: &str,
        package: &str,
        activity: Option<&str>,
    ) -> Result<(), Failure> {
        const MAIN: &str = "android.intent.action.MAIN";
        const LAUNCHER: &str = "android.intent.category.LAUNCHER";
        let start = |component: &str| {
            let component = quoted(component);
            let words = ["am", "start", "-a", MAIN, "-c", LAUNCHER, "-n", &component];
            self.shell(serial, &words)
        };
        let out = if let Some(activity) = activity {
            let component = quoted(&format!("{package}/{activity}"));
            self.shell(serial, &["am", "start", "-n", &component])?
        } else {
            let package_quoted = quoted(package);
            let found = self.shell(
                serial,
                &[
                    "cmd",
                    "package",
                    "query-activities",
                    "--brief",
                    "-a",
                    MAIN,
                    "-c",
                    LAUNCHER,
                    &package_quoted,
                ],
            );
            let component = found.ok().and_then(|found| {
                let prefix = format!("{package}/");
                let mut lines = found.stdout.lines().map(str::trim);
                lines
                    .find(|line| line.starts_with(&prefix))
                    .map(str::to_owned)
            });
            match component {
                Some(component) => start(&component)?,
                None => self.shell(
                    serial,
                    &[
                        "monkey",
                        "-p",
                        &package_quoted,
                        "-c",
                        LAUNCHER,
                        "--pct-syskeys",
                        "0",
                        "1",
                    ],
                )?,
            }
        };
        let text = format!("{}\n{}", out.stdout, out.stderr);
        if text.contains("Error:") || text.contains("No activities found") {
            return Err(error(format!("launch failed: {}", text.trim())));
        }
        out.checked("launch").map(drop)
    }

    pub fn install(&self, serial: &str, apk: &Path, reinstall: bool) -> Result<(), Failure> {
        let apk = apk.to_string_lossy();
        let mut words = vec!["-s", serial, "install"];
        if reinstall {
            words.push("-r");
        }
        words.push(&apk);
        let out = self.adb(&words, Duration::from_mins(5))?;
        let text = format!("{}{}", out.stdout, out.stderr);
        // `adb install` can exit 0 and print "Failure [...]".
        if !out.ok || text.contains("Failure") {
            return Err(error(format!("adb install failed: {}", text.trim())));
        }
        Ok(())
    }

    pub fn open_url(&self, serial: &str, link: &str) -> Result<(), Failure> {
        let link = quoted(link);
        let words = [
            "am",
            "start",
            "-a",
            "android.intent.action.VIEW",
            "-d",
            &link,
        ];
        let out = self.shell(serial, &words)?;
        let text = format!("{}\n{}", out.stdout, out.stderr);
        if text
            .to_ascii_lowercase()
            .contains("unable to resolve intent")
        {
            return Err(Failure::new(
                "emulator_url_unhandled",
                "No app on the device opens that address.",
            ));
        }
        if let Some(line) = text.lines().find(|l| l.trim_start().starts_with("Error:")) {
            return Err(error(format!("adb open link failed: {}", line.trim())));
        }
        out.checked("adb open link").map(drop)
    }

    pub fn rotate(&self, serial: &str, orientation: &str) -> Result<(), Failure> {
        let turns = match orientation {
            "portrait" => 0,
            "landscape_left" => 1,
            "portrait_upside_down" => 2,
            "landscape_right" => 3,
            _ => {
                return Err(Failure::argument(
                    "The orientation is portrait, landscape_left, portrait_upside_down or landscape_right.",
                ));
            }
        };
        let put = |name: &str, value: &str| {
            let words = ["settings", "put", "system", name, value];
            self.shell(serial, &words)?.checked("adb rotate")
        };
        put("accelerometer_rotation", "0")?;
        // A tablet is wide as it stands, so its turns are counted from there.
        let size = self.shell(serial, &["wm", "size"]).ok();
        let size = size.and_then(|out| parse_wm_size(&out.stdout));
        let offset = if size.is_some_and(|(width, height)| width > height) {
            3
        } else {
            0
        };
        put("user_rotation", &((turns + offset) % 4).to_string()).map(drop)
    }

    /// The last lines of the log, each taken apart.
    pub fn logcat(&self, serial: &str, lines: Option<u64>) -> Result<Vec<Value>, Failure> {
        let lines = lines.map(|lines| lines.to_string());
        let mut words = vec!["-s", serial, "logcat", "-d", "-v", "threadtime"];
        if let Some(lines) = &lines {
            words.extend(["-t", lines]);
        }
        let text = self.adb(&words, ADB_TIME)?.checked("adb logcat")?;
        Ok(text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(parse_logcat)
            .collect())
    }
}

/// Start the virtual device `name`, which goes on after the command has ended.
fn start(
    emulator: &Path,
    name: &str,
    gpu: Option<&str>,
    log: &Path,
) -> Result<std::process::Child, Failure> {
    use std::os::unix::process::CommandExt as _;

    let out = fs::File::create(log).map_err(Failure::runtime)?;
    let err = out.try_clone().map_err(Failure::runtime)?;
    let mut command = Command::new(emulator);
    command.args(["-avd", name]);
    if let Some(gpu) = gpu {
        command.args(["-gpu", gpu]);
    }
    command
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        // Not stopped with the terminal that the command was typed in.
        .process_group(0)
        .spawn()
        .map_err(|why| error(format!("{}: {why}", emulator.display())))
}

/// One line of `logcat -v threadtime`.
pub fn parse_logcat(line: &str) -> Value {
    let whole = || json!({ "message": line });
    let mut rest = line;
    let mut word = || {
        let (word, after) = rest.trim_start().split_once(char::is_whitespace)?;
        rest = after;
        Some(word)
    };
    let (Some(date), Some(time), Some(pid), Some(tid), Some(level)) =
        (word(), word(), word(), word(), word())
    else {
        return whole();
    };
    let (Ok(pid), Ok(tid)) = (pid.parse::<u32>(), tid.parse::<u32>()) else {
        return whole();
    };
    let split = rest.split_once(": ").or_else(|| {
        let tag = rest.strip_suffix(':')?;
        Some((tag, ""))
    });
    let (Some((tag, message)), 1) = (split, level.len()) else {
        return whole();
    };
    let mut entry = Map::new();
    entry.insert("timestamp".to_owned(), json!(format!("{date} {time}")));
    entry.insert("pid".to_owned(), json!(pid));
    entry.insert("tid".to_owned(), json!(tid));
    entry.insert("level".to_owned(), json!(level));
    entry.insert("tag".to_owned(), json!(tag.trim()));
    entry.insert("message".to_owned(), json!(message.trim()));
    Value::Object(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_tools_print_is_read() {
        let devices = parse_devices(
            "* daemon started successfully\nList of devices attached\nemulator-5554 device product:sdk model:Pixel_8 transport_id:1\nX1 unauthorized\n\n",
        );
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].model.as_deref(), Some("Pixel_8"));
        assert!(devices[0].is_emulator() && !devices[1].is_emulator());
        assert_eq!(
            parse_wm_size("Physical size: 1080x2400\nOverride size: 720x1600\n"),
            Some((720, 1600))
        );
        let displays = "mDisplayId=2\n init=1x1 cur=1x1\nmDisplayId=0\n init=1080x2400 cur=2400x1080 app=1x1\n";
        assert_eq!(parse_display_size(displays), Some((2400, 1080)));
        assert_eq!(pixel(0.5, 1080), 540);
        assert_eq!(pixel(1.0, 1080), 1079);
        assert_eq!(quoted("it's"), "'it'\\''s'");
        let line = parse_logcat("01-02 03:04:05.678  123  456 E Tag Name: it broke: badly");
        assert_eq!(line["tag"], "Tag Name");
        assert_eq!(line["message"], "it broke: badly");
        assert_eq!(
            parse_logcat("--------- beginning of main")["message"],
            "--------- beginning of main"
        );
    }

    #[test]
    fn the_sdk_that_has_an_emulator_is_taken_first() {
        let root = std::env::temp_dir().join(format!("orcxide-sdk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for file in [
            "a/platform-tools/adb",
            "b/platform-tools/adb",
            "b/emulator/emulator",
            "bin/adb",
        ] {
            let file = root.join(file);
            fs::create_dir_all(file.parent().expect("parent")).expect("directory");
            fs::write(file, "").expect("written");
        }
        let found = |variables: &[(&str, &str)]| {
            Sdk::discover(|name| {
                let found = variables.iter().find(|(known, _)| *known == name)?;
                Some(root.join(found.1).into_os_string())
            })
        };
        let full = found(&[("ANDROID_HOME", "a"), ("ANDROID_SDK_ROOT", "b")]).expect("found");
        assert_eq!(full.adb, root.join("b/platform-tools/adb"));
        let only_path = found(&[("PATH", "bin")]).expect("found");
        assert_eq!(
            only_path,
            Sdk {
                adb: root.join("bin/adb"),
                emulator: None
            }
        );
        assert_eq!(found(&[("HOME", "nowhere")]), None);
        let _ = fs::remove_dir_all(&root);
    }
}
