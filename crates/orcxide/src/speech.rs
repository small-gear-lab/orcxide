// The speech models with their pinned files, and how they are downloaded and checked, follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/main/speech/model-catalog.ts
//   src/main/speech/speech-model-gguf-downloads.ts
//   src/main/speech/model-manager.ts
//   src/main/speech/speech-model-file-verification.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What voice dictation needs beside the window: the models on this machine, the recording from the microphone, and
//! the engine that turns it into text.

use std::fmt::Write as _;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use sha2::{Digest as _, Sha256};
use transcribe_cpp::RunOptions;

pub mod cloud;
pub mod live;
mod meter;
pub use meter::Meter;

/// Where the models are published.
pub const HUB: &str = "https://huggingface.co";

/// The samples of a second, which is what every model listens at.
pub const RATE: usize = 16_000;

/// A recording that is sent to a service ends here at the latest; one that is recognized on this machine has no end of
/// its own.
pub const CLOUD_SECONDS: u32 = 10 * 60;

/// A model that can be downloaded: one file, pinned by revision and hash.
pub struct Model {
    pub id: &'static str,
    pub label: &'static str,
    repository: &'static str,
    revision: &'static str,
    file: &'static str,
    pub size: u64,
    sha256: &'static str,
    pub licence: &'static str,
}

macro_rules! models {
    ($($id:literal $label:literal $repository:literal $revision:literal $file:literal $size:literal
       $sha256:literal $licence:literal;)+) => {
        /// The local models of Orca that transcribe.cpp runs.
        pub const MODELS: &[Model] = &[$(Model {
            id: $id,
            label: $label,
            repository: concat!("handy-computer/", $repository),
            revision: $revision,
            file: $file,
            size: $size,
            sha256: $sha256,
            licence: $licence,
        }),+];
    };
}

models! {
    "parakeet-tdt-0.6b-v3-int8" "Parakeet TDT v3" "parakeet-tdt-0.6b-v3-gguf"
        "85ac09ea12fc4b1112fa76810059364bc6adc9de" "parakeet-tdt-0.6b-v3-Q8_0.gguf" 739_508_576
        "5859f77944efcd8eafa23a6350731960b2b55b2203df51f319665c807d802cc7" "CC-BY-4.0";
    "parakeet-unified-en-0.6b" "Parakeet Unified EN" "parakeet-unified-en-0.6b-gguf"
        "843b1b175ace04f5a89d379c79e2518c0d065b25" "parakeet-unified-en-0.6b-Q8_0.gguf" 731_357_568
        "4b50b6dd862bf6e346929aaf4f5eaacec003bfa3f56462d6c874b41ef2f38795" "NVIDIA Open Model License";
    "parakeet-tdt-0.6b-v2-int8" "Parakeet TDT v2" "parakeet-tdt-0.6b-v2-gguf"
        "07cee0616125a08ef619729bb47f40ef747e4bc4" "parakeet-tdt-0.6b-v2-Q8_0.gguf" 729_574_912
        "f0d0e99cebb6d3b83f1f7069b82b5d3c2e39a54545b0da039cb4bafd9c4e5caa" "CC-BY-4.0";
    "whisper-tiny" "Whisper Tiny" "whisper-tiny-gguf"
        "6687f30c99641ee265df421e582354adbc8848fc" "whisper-tiny-Q8_0.gguf" 45_981_088
        "325b9c7997cd1eff81ef709d55766565e71be696130cc3a3d444713798706834" "Apache-2.0";
    "whisper-large-v3-turbo" "Whisper Large v3 Turbo" "whisper-large-v3-turbo-gguf"
        "5eaf945c7978e564bae5b28a5b1639dd93c2bfb1" "whisper-large-v3-turbo-Q8_0.gguf" 886_381_760
        "b2e30cc286bc9f3aba4db9099fc7403543497c05ce7100d0d83091ddfd25a183" "MIT";
    "sense-voice-zh-en-ja-ko-yue" "SenseVoice" "SenseVoiceSmall-gguf"
        "4a08b8e900b38a977e32eb08d5d0697d6e72ba04" "SenseVoiceSmall-Q8_0.gguf" 252_684_608
        "6c759ee4c9748c9b3f7a5a60ca74f0f7e685fb9d45d1378fce7cfd62f59adf29" "FunASR Model License";
    "nemotron-3.5-asr-streaming-0.6b" "Nemotron 3.5" "nemotron-3.5-asr-streaming-0.6b-gguf"
        "6d44e540bc31b0de1dbe174a3cea87f53a7f22fb" "nemotron-3.5-asr-streaming-0.6b-Q8_0.gguf" 751_094_240
        "b94545b313b3223fda7b2857a52681da813935c2127643d1e9ff0c23d988089c" "OpenMDW-1.1";
}

impl Model {
    /// Where the file of the model is, when it was downloaded into `directory`.
    pub fn path(&self, directory: &Path) -> PathBuf {
        directory.join(self.id).join(self.file)
    }

    /// The languages that this model writes when `setting` is the language of the settings; none when unknown.
    pub fn languages<'a>(&self, setting: &'a str) -> Vec<&'a str> {
        if ["parakeet-unified-en-0.6b", "parakeet-tdt-0.6b-v2-int8"].contains(&self.id) {
            vec!["en"]
        } else if setting == "auto" {
            Vec::new()
        } else {
            vec![setting]
        }
    }

    pub fn downloaded(&self, directory: &Path) -> bool {
        self.path(directory).is_file()
    }

    /// Fetch the file from `hub` with curl, which follows the proxy that was set, and keep it only when it is the
    /// pinned one.
    pub fn download(&self, hub: &str, directory: &Path) -> Result<(), String> {
        let target = self.path(directory);
        let part = target.with_extension("part");
        fs::create_dir_all(directory.join(self.id)).map_err(|error| error.to_string())?;
        let url = format!(
            "{hub}/{}/resolve/{}/{}?download=true",
            self.repository, self.revision, self.file
        );
        let fetched = Command::new("curl")
            .args(["--fail", "--silent", "--show-error", "--location"])
            .args(["--max-filesize", &self.size.to_string(), "--output"])
            .arg(&part)
            .arg(url)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("curl: {error}"))
            .and_then(|done| {
                if done.status.success() {
                    Ok(())
                } else {
                    Err(String::from_utf8_lossy(&done.stderr).trim().to_owned())
                }
            })
            .and_then(|()| self.verify(&part))
            .and_then(|()| fs::rename(&part, &target).map_err(|error| error.to_string()));
        if fetched.is_err() {
            let _ = fs::remove_file(&part);
        }
        fetched
    }

    fn verify(&self, file: &Path) -> Result<(), String> {
        let mut read = fs::File::open(file).map_err(|error| error.to_string())?;
        let mut hash = Sha256::new();
        let mut chunk = vec![0; 1 << 16];
        let mut size = 0_u64;
        loop {
            let length = read.read(&mut chunk).map_err(|error| error.to_string())?;
            if length == 0 {
                break;
            }
            size += length as u64;
            hash.update(&chunk[..length]);
        }
        let digest = hash
            .finalize()
            .iter()
            .fold(String::new(), |mut digest, byte| {
                // Writing into a string does not fail.
                let _ = write!(digest, "{byte:02x}");
                digest
            });
        if size == self.size && digest == self.sha256 {
            Ok(())
        } else {
            Err(format!("{}: sha256", self.file))
        }
    }

    pub fn delete(&self, directory: &Path) -> Result<(), String> {
        fs::remove_dir_all(directory.join(self.id)).map_err(|error| error.to_string())
    }
}

pub fn model(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.id == id)
}

/// The commands that write what the microphone hears as 16 kHz mono PCM, the first that is there being used.
pub fn recorders() -> Vec<Vec<String>> {
    let command = |parts: &[&str]| parts.iter().map(|&part| part.to_owned()).collect();
    vec![
        // PulseAudio and PipeWire.
        command(&[
            "parec",
            "--raw",
            "--rate=16000",
            "--channels=1",
            "--format=s16le",
        ]),
        // ALSA.
        command(&[
            "arecord", "-q", "-t", "raw", "-f", "S16_LE", "-r", "16000", "-c", "1",
        ]),
    ]
}

/// The command that lists what there is to listen to.
pub fn lister() -> Vec<String> {
    ["pactl", "-f", "json", "list", "sources"]
        .map(str::to_owned)
        .to_vec()
}

/// Something to listen to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub name: String,
    pub label: String,
}

/// What `lister` says there is, without what only repeats the loudspeakers; nothing when it cannot be asked.
pub fn sources(lister: &[String]) -> Vec<Source> {
    let Some((program, arguments)) = lister.split_first() else {
        return Vec::new();
    };
    let said = Command::new(program)
        .args(arguments)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout).ok())
        .unwrap_or_default();
    said.iter()
        .filter_map(|source| {
            let name = source.get("name")?.as_str()?;
            if name.ends_with(".monitor") {
                return None;
            }
            let label = source
                .get("description")
                .and_then(serde_json::Value::as_str);
            Some(Source {
                name: name.to_owned(),
                label: label.unwrap_or(name).to_owned(),
            })
        })
        .collect()
}

/// The commands that play 16 kHz mono PCM from their input, the first that is there being used.
pub fn players() -> Vec<Vec<String>> {
    let command = |parts: &[&str]| parts.iter().map(|&part| part.to_owned()).collect();
    vec![
        command(&[
            "pacat",
            "--raw",
            "--rate=16000",
            "--channels=1",
            "--format=s16le",
        ]),
        command(&[
            "aplay", "-q", "-t", "raw", "-f", "S16_LE", "-r", "16000", "-c", "1",
        ]),
    ]
}

/// Samples that are being played, until they are over or this is dropped.
pub struct Playback(Child);

impl Playback {
    pub fn start(players: &[Vec<String>], samples: &[f32]) -> Option<Self> {
        players.iter().find_map(|player| {
            let (program, arguments) = player.split_first()?;
            let mut program = Command::new(program)
                .args(arguments)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            #[allow(clippy::cast_possible_truncation)]
            let pcm: Vec<u8> = samples
                .iter()
                .flat_map(|sample| ((sample * 32_768.0) as i16).to_le_bytes())
                .collect();
            if let Some(mut input) = program.stdin.take() {
                // It takes what it plays as fast as it plays it.
                thread::spawn(move || {
                    let _ = std::io::Write::write_all(&mut input, &pcm);
                });
            }
            Some(Self(program))
        })
    }

    pub fn over(&mut self) -> bool {
        !matches!(self.0.try_wait(), Ok(None))
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What a recording has heard so far.
#[derive(Default)]
struct Heard {
    pcm: Vec<u8>,
    meter: Meter,
    /// The most bytes that are kept.
    longest: Option<usize>,
}

/// A recording that goes on until it is stopped or dropped.
pub struct Recording {
    program: Child,
    reader: Option<JoinHandle<()>>,
    heard: Arc<Mutex<Heard>>,
}

/// Take in what the recorder writes, and measure each window of it.
fn listen(mut output: impl std::io::Read, heard: &Mutex<Heard>) {
    let mut chunk = [0; 2 * meter::WINDOW];
    let mut measured = 0;
    loop {
        // What was read before a failure is still what was said.
        let Ok(length @ 1..) = output.read(&mut chunk) else {
            return;
        };
        let mut heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
        let longest = heard.longest.unwrap_or(usize::MAX);
        let room = longest.saturating_sub(heard.pcm.len());
        heard.pcm.extend_from_slice(&chunk[..length.min(room)]);
        while heard.pcm.len() - measured >= 2 * meter::WINDOW {
            let window = samples(&heard.pcm[measured..measured + 2 * meter::WINDOW]);
            heard.meter.hear(&window, Instant::now());
            measured += 2 * meter::WINDOW;
        }
        drop(heard);
        if room <= length {
            return;
        }
    }
}

impl Recording {
    pub fn start(recorders: &[Vec<String>], source: Option<&str>) -> Result<Self, String> {
        let mut failed = String::new();
        for recorder in recorders {
            let Some((program, arguments)) = recorder.split_first() else {
                continue;
            };
            let mut command = Command::new(program);
            // Both PulseAudio's programs and ALSA's way to it listen to this one.
            if let Some(source) = source {
                command.env("PULSE_SOURCE", source);
            }
            let spawned = command
                .args(arguments)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn();
            match spawned {
                Ok(mut program) => {
                    let output = program.stdout.take();
                    let heard = Arc::<Mutex<Heard>>::default();
                    let into = Arc::clone(&heard);
                    let reader = thread::spawn(move || {
                        if let Some(output) = output {
                            listen(output, &into);
                        }
                    });
                    return Ok(Self {
                        program,
                        reader: Some(reader),
                        heard,
                    });
                }
                Err(error) => failed = format!("{program}: {error}"),
            }
        }
        Err(failed)
    }

    /// How loud it is now, and when speech was last heard.
    pub fn meter(&self) -> Meter {
        self.heard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .meter
    }

    /// Keep no more than the first `samples` of what is heard.
    pub fn bound(&self, samples: usize) {
        self.heard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .longest = Some(2 * samples);
    }

    /// What was heard after the first `taken` samples.
    pub fn since(&self, taken: usize) -> Vec<f32> {
        let heard = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        samples(heard.pcm.get(2 * taken..).unwrap_or_default())
    }

    /// End the recording and give its samples.
    pub fn stop(mut self) -> Vec<f32> {
        let _ = self.program.kill();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        let heard = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        samples(&heard.pcm)
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}

fn samples(pcm: &[u8]) -> Vec<f32> {
    let (pairs, _) = pcm.as_chunks::<2>();
    pairs
        .iter()
        .map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32_768.0)
        .collect()
}

/// A loaded model: it turns samples into text. `language` is a code, or `auto`.
pub type Run = dyn Fn(&[f32], &str) -> Result<String, String> + Send + Sync;

/// Load the model in the file, on a graphics card when `gpu` allows it.
pub fn load(model: &Path, gpu: bool) -> Result<Arc<Run>, String> {
    let options = |backend| transcribe_cpp::ModelOptions {
        backend,
        ..transcribe_cpp::ModelOptions::default()
    };
    let on = |backend| {
        let model = transcribe_cpp::Model::load_with(model, &options(backend))
            .map_err(|error| error.to_string())?;
        Ok(run_of(model))
    };
    if !(gpu && GPU_BUILT) {
        return on(transcribe_cpp::Backend::Cpu);
    }
    let marker = gpu::marker(model);
    gpu::guarded(&marker, &gpu::key(), |on_gpu| {
        on(if on_gpu {
            transcribe_cpp::Backend::Auto
        } else {
            transcribe_cpp::Backend::Cpu
        })
    })
}

/// Whether this program was built to use a graphics card.
pub const GPU_BUILT: bool = cfg!(feature = "voice-gpu");

fn run_of(model: transcribe_cpp::Model) -> Arc<Run> {
    Arc::new(move |samples, language| {
        let options = RunOptions {
            language: (language != "auto").then(|| language.to_owned()),
            ..RunOptions::default()
        };
        model
            .session()
            .and_then(|mut session| session.run(samples, &options))
            .map(|transcript| transcript.text.trim().to_owned())
            .map_err(|error| error.to_string())
    })
}

/// What keeps a graphics card that failed from being tried again and again, as Orca's marker does.
mod gpu {
    use std::path::{Path, PathBuf};

    pub(super) fn marker(model: &Path) -> PathBuf {
        model.with_file_name("speech-gpu-failed.json")
    }

    /// The card is tried again once the engine or the system changes.
    pub(super) fn key() -> String {
        let system = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
        format!(
            "{}|{}|{}|{}",
            transcribe_cpp::version(),
            std::env::consts::OS,
            std::env::consts::ARCH,
            system.trim()
        )
    }

    fn failed(marker: &Path, key: &str) -> bool {
        std::fs::read_to_string(marker)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .is_some_and(|value| value["key"] == key)
    }

    /// `load(true)` on the card, unless it failed before; `load(false)` on the processor. The marker is written
    /// before the card is tried and taken away when it loaded, so that one that takes the program with it is not
    /// tried again either.
    pub(super) fn guarded<T>(
        marker: &Path,
        key: &str,
        load: impl Fn(bool) -> Result<T, String>,
    ) -> Result<T, String> {
        if failed(marker, key) {
            return load(false);
        }
        let note = serde_json::json!({ "key": key }).to_string();
        if let Err(error) = std::fs::write(marker, note) {
            eprintln!("orcxide: could not write {}: {error}", marker.display());
        }
        // The marker stays when the card does not load.
        let Ok(loaded) = load(true) else {
            return load(false);
        };
        if let Err(error) = std::fs::remove_file(marker) {
            eprintln!("orcxide: could not remove {}: {error}", marker.display());
        }
        Ok(loaded)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_card_that_failed_is_not_tried_again_until_the_key_changes() {
            let scratch = std::env::temp_dir().join(format!("orcxide-gpu-{}", std::process::id()));
            std::fs::create_dir_all(&scratch).expect("directory");
            let marker = marker(&scratch.join("model.gguf"));
            let failing = |on_gpu: bool| {
                if on_gpu {
                    Err("no card".to_owned())
                } else {
                    Ok("processor")
                }
            };
            let working = |on_gpu: bool| Ok(if on_gpu { "card" } else { "processor" });
            assert_eq!(guarded(&marker, "1", working), Ok("card"));
            assert!(!marker.exists());
            assert_eq!(guarded(&marker, "1", failing), Ok("processor"));
            assert_eq!(guarded(&marker, "1", working), Ok("processor"));
            assert_eq!(guarded(&marker, "2", working), Ok("card"));
            std::fs::remove_dir_all(&scratch).expect("removed");
        }
    }
}

/// The model that stays loaded between dictations.
#[derive(Default)]
pub struct Engine {
    held: Mutex<Option<(PathBuf, Arc<Run>)>>,
}

impl Engine {
    /// The model in the file: the one that is held, or else loaded by `load` and held from now on.
    pub fn model(
        &self,
        file: &Path,
        load: impl FnOnce(&Path) -> Result<Arc<Run>, String>,
    ) -> Result<Arc<Run>, String> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((of, model)) = held.as_ref()
            && of == file
        {
            return Ok(Arc::clone(model));
        }
        // The other one is freed before this one takes its memory.
        *held = None;
        let model = load(file)?;
        *held = Some((file.to_owned(), Arc::clone(&model)));
        drop(held);
        Ok(model)
    }

    pub fn unload(&self) {
        *self.held.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    #[cfg(test)]
    pub fn loaded(&self) -> bool {
        self.held.lock().expect("held").is_some()
    }
}

#[cfg(test)]
pub mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::TcpListener;

    use super::*;

    /// Stands in for a model: its bytes are these.
    pub const SMALL: Model = Model {
        id: "small",
        label: "Small",
        repository: "owner/small",
        revision: "0",
        file: "small.gguf",
        size: 5,
        sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        licence: "MIT",
    };

    /// A hub on this machine that answers every request with `body`, and the paths it was asked for.
    fn hub(body: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let address = format!("http://{}", listener.local_addr().expect("address"));
        let (asked, paths) = std::sync::mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut lines = BufReader::new(&stream).lines();
                let request = lines.next().and_then(Result::ok).unwrap_or_default();
                while lines
                    .next()
                    .and_then(Result::ok)
                    .is_some_and(|l| !l.is_empty())
                {}
                let _ = asked.send(request);
                let _ = write!(
                    &stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (address, paths)
    }

    #[test]
    fn only_the_pinned_file_is_kept() {
        let directory = tempfile_directory("speech-download");
        let (address, paths) = hub("hello");
        SMALL.download(&address, &directory).expect("downloaded");
        assert_eq!(
            paths.recv().expect("asked"),
            "GET /owner/small/resolve/0/small.gguf?download=true HTTP/1.1"
        );
        assert!(SMALL.downloaded(&directory));
        SMALL.delete(&directory).expect("deleted");
        assert!(!SMALL.downloaded(&directory));

        let (address, _paths) = hub("other");
        SMALL.download(&address, &directory).expect_err("refused");
        assert!(!SMALL.downloaded(&directory));
        assert_eq!(
            fs::read_dir(directory.join("small"))
                .expect("there")
                .count(),
            0
        );
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn what_the_recorder_writes_is_heard() {
        let recorder = ["printf", "\\000\\100\\000\\300"].map(str::to_owned);
        let missing = vec!["/nonexistent/recorder".to_owned()];
        let mut recording = Recording::start(&[missing, recorder.to_vec()], None).expect("started");
        // The stand-in ends by itself; a microphone goes on until it is stopped. Its end is
        // waited for, however long a busy machine takes to run it.
        recording.program.wait().expect("ended");
        assert_eq!(recording.stop(), [0.5, -0.5]);
        Recording::start(&[], None)
            .map(drop)
            .expect_err("nothing to record with");
    }

    #[test]
    fn what_repeats_the_loudspeakers_is_not_a_microphone() {
        let said = r#"[{"name":"out.monitor","description":"Monitor"},{"name":"mic","description":"A mic"}]"#;
        let lister = ["printf", "%s", said].map(str::to_owned);
        let mic = super::Source {
            name: "mic".to_owned(),
            label: "A mic".to_owned(),
        };
        assert_eq!(super::sources(&lister), [mic]);
        let none = super::sources(&["/nonexistent/pactl".to_owned()]);
        assert_eq!(none, [] as [super::Source; 0]);
    }

    /// An empty directory of this test alone.
    pub fn tempfile_directory(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        directory
    }
}
