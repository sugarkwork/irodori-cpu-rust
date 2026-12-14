//! Optional isolated speech.cpp v0.18.0 Vulkan worker; the CPU path is unchanged.
use super::{emit, error, wave, Map, Value, R, STANDARD};
use base64::Engine as _;
use serde_json::json;
use std::{
    env,
    io::{self, BufRead, BufReader, BufWriter},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::Instant,
};
#[cfg(windows)]
use std::os::windows::process::CommandExt;

const PINNED_VERSION: &str = "speech.cpp 0.18.0, ";
const LINE_LIMIT: usize = 65_536;
const MAX_SEED: u64 = 9_007_199_254_740_991;
const SYNTH_ID: &str = "irodori-say";

fn local_file(input: &str, label: &str) -> R<PathBuf> {
    let file = PathBuf::from(input);
    let abs = if file.is_absolute() { file } else { env::current_dir()?.join(file) };
    if abs.is_file() {
        Ok(abs)
    } else {
        Err(format!("{label} must be an existing local file: {}", abs.display()).into())
    }
}

fn vk_name(name: &str) -> bool {
    name.strip_prefix("Vulkan").is_some_and(|suffix| {
        !suffix.is_empty() && suffix.len() <= 3 && suffix.bytes().all(|c| c.is_ascii_digit())
    })
}

fn command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    // Child runs headless even if a Unity-launched wrapper has no console.
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    cmd
}

pub struct SpeechWorker {
    child: Child,
    input: BufWriter<ChildStdin>,
    output: BufReader<ChildStdout>,
    ready: Value,
    sample_rate: u32,
    fixed: bool,
}

impl Drop for SpeechWorker {
    fn drop(&mut self) {
        // This is only the exact child spawned by open(), never a search by process name.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl SpeechWorker {
    pub fn open(exe: Option<&str>, selected: Option<&str>, model: &str,
                threads: i32, voice: Option<&str>, no_warmup: bool) -> R<Self> {
        let exe = if let Some(s) = exe {
            local_file(s, "speech backend")?
        } else {
            let dir = env::current_exe()?.parent().ok_or("missing executable directory")?.to_owned();
            let exe = dir.join("speech-backend").join("speech.exe");
            if !exe.is_file() {
                return Err("Vulkan backend missing; set --speech-exe to the pinned speech.cpp 0.18.0 speech.exe".into());
            }
            exe
        };
        let v = command(&exe).arg("--version").output()?;
        let version = std::str::from_utf8(&v.stdout)?.trim();
        if !v.status.success() || !version.starts_with(PINNED_VERSION) {
            return Err(format!("Vulkan backend must be speech.cpp 0.18.0, got {version:?}").into());
        }
        let device = selected.unwrap_or("Vulkan0");
        if !vk_name(device) {
            return Err("--vulkan-device must be Vulkan<N>; no automatic CPU fallback".into());
        }
        let model = local_file(model, "GGUF model")?;
        let voice = voice.map(|s| local_file(s, "reference voice")).transpose()?;
        let mut cmd = command(&exe);
        cmd.arg("worker").arg(model).arg("--threads").arg(threads.to_string())
            .arg("--device").arg(device);
        if no_warmup {cmd.arg("--no-warmup");}
        if let Some(ref voice) = voice {
            let mut arg = std::ffi::OsString::from("fixed=");
            arg.push(voice);
            cmd.arg("--add-voice").arg(arg);
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()?;
        eprintln!("speech.cpp Vulkan backend pid={}", child.id());
        let input = BufWriter::new(child.stdin.take().expect("piped stdin"));
        let output = BufReader::new(child.stdout.take().expect("piped stdout"));
        let mut e = Self {child, input, output, ready: Value::Null, sample_rate: 0, fixed: voice.is_some()};
        let mut ready = e.read()?;
        let info = &ready["model"];
        if ready["type"] != "ready" || ready["protocol"] != 4 || info["device"] != device
            || info["architecture"] != "irodori-tts" || info["layout"] != 5
            || info["task"] != "synthesis" || info["sample_rate"] != 48_000
            || !matches!(info["name"].as_str(), Some("Irodori-TTS-v5-Small" | "Irodori-TTS-v5-Small-MF")) {
            return Err(format!("unexpected speech backend readiness: {ready}").into());
        }
        e.sample_rate = 48_000;
        ready["runtime"] = json!("irodori-cpu-rust");
        ready["native_core"] = json!("speech.cpp v0.18.0 child process");
        ready["backend_pid"] = json!(e.child.id());
        ready["backend_warmup"] = json!(!no_warmup);
        ready["model"]["backend"] = json!("Vulkan");
        ready["model"]["meanflow"] = json!(ready["model"]["name"] == "Irodori-TTS-v5-Small-MF");
        ready["model"]["tags"] = json!(true);
        ready["model"]["threads_requested"] = json!(threads);
        ready["model"]["voices"] = json!(if e.fixed {vec!["none", "fixed"]} else {vec!["none"]});
        ready["defaults"]["steps"] = json!(if ready["model"]["meanflow"] == true {4} else {40});
        e.ready=ready;
        Ok(e)
    }

    fn read(&mut self) -> R<Value> {
        let mut line = String::new();
        if self.output.read_line(&mut line)? == 0 {
            return Err("speech.cpp closed stdout unexpectedly".into());
        }
        Ok(serde_json::from_str(&line)?)
    }

    fn relay(&mut self, req: &Value, mut send: impl FnMut(&Value) -> R<()>) -> R<()> {
        emit(&mut self.input, req)?;
        loop {
            let response = self.read()?;
            if response["id"] != req["id"] {
                return Err("response id differs from request".into());
            }
            let terminal = match response["type"].as_str() {
                Some("end" | "error" | "cancelled") => true,
                Some("chunk" | "progress") => false,
                _ => return Err("unknown response type from speech.cpp".into()),
            };
            send(&response)?;
            if terminal {return Ok(())}
        }
    }

    fn voice(&self) -> &'static str { if self.fixed {"fixed"} else {"none"} }

    pub fn serve(&mut self) -> R<()> {
        let mut w = BufWriter::new(io::stdout().lock());
        emit(&mut w, &self.ready)?;
        let mut input = BufReader::new(io::stdin().lock());
        while let Some(line) = read_bounded(&mut input)? {
            let Some(line) = line else {
                emit(&mut w, &error(None, "invalid_argument", "request too large"))?;
                continue;
            };
            let Ok(Value::Object(mut req)) = serde_json::from_slice::<Value>(&line) else {
                emit(&mut w, &error(None, "invalid_argument", "expected a JSON object"))?;
                continue;
            };
            if req.get("type").and_then(Value::as_str) == Some("cancel") {continue}
            let Some(id) = req.get("id").and_then(Value::as_str).filter(|s| !s.is_empty() && s.len()<256).map(str::to_owned) else {
                emit(&mut w, &error(None, "invalid_argument", "nonempty id required"))?;
                continue;
            };
            match req.get("type").and_then(Value::as_str) {
                Some("info") => {
                    emit(&mut w, &json!({"type":"end","id":id,"info":self.ready}))?;
                    continue;
                },
                Some("synthesize") => {},
                _ => {
                    emit(&mut w, &error(Some(&id), "unsupported", "synthesize and info are supported"))?;
                    continue;
                }
            }
            req.entry("voice").or_insert(json!(self.voice()));
            if let Some(reason)=validate(&req,self.fixed) {
                emit(&mut w, &error(Some(&id), "invalid_argument", reason))?;
                continue;
            }
            self.relay(&Value::Object(req), |r| emit(&mut w, r))?;
        }
        Ok(())
    }

    pub fn write_wav(&mut self, text: &str, mut options: Map<String,Value>, seed: u64, output: &str) -> R<()> {
        options.extend([
            ("type".to_owned(), json!("synthesize")), ("id".to_owned(), json!(SYNTH_ID)),
            ("text".to_owned(), json!(text)), ("voice".to_owned(), json!(self.voice())),
            ("seed".to_owned(), json!(seed))
        ]);
        if let Some(reason)=validate(&options,self.fixed) {return Err(reason.into())}
        let t = Instant::now();
        let mut pcm = Vec::new();
        let mut wanted = 0;
        let mut finish = None;
        let max = 120 * self.sample_rate as usize;
        self.relay(&Value::Object(options), |r| {
            match r["type"].as_str() {
                Some("chunk") => {
                    if r["seq"] != wanted {return Err("unexpected PCM sequence".into())}
                    let bytes = STANDARD.decode(r["pcm"].as_str().ok_or("missing PCM")?)?;
                    if bytes.is_empty() || bytes.len()%2 != 0 || pcm.len()+bytes.len()>max {return Err("invalid or oversized PCM".into())}
                    pcm.extend(bytes);
                    wanted += 1;
                },
                Some("end") => {finish=r["samples"].as_u64();}
                Some("error"|"cancelled") => return Err(format!("Vulkan synthesis failed: {r}").into()),
                _ => {}
            }
            Ok(())
        })?;
        if pcm.is_empty() || finish != Some(pcm.len() as u64/2) {return Err("incomplete PCM".into())}
        wave(Path::new(output), &pcm, self.sample_rate)?;
        eprintln!("Vulkan wrote {:.2}s audio / {:.3}s worker wall", pcm.len() as f64 / 2.0 / self.sample_rate as f64, t.elapsed().as_secs_f64());
        Ok(())
    }
}

fn validate(req: &Map<String,Value>, fixed: bool) -> Option<&'static str> {
    if !req.get("text").and_then(Value::as_str).is_some_and(|s| !s.is_empty() && s.len()<=8192 && !s.contains('\0')) {
        return Some("text must contain 1–8192 UTF-8 bytes and no NUL");
    }
    if !matches!(req.get("voice").and_then(Value::as_str), Some("none"))
        && !(fixed && req.get("voice").and_then(Value::as_str)==Some("fixed")) {
        return Some("unknown voice");
    }
    if req.get("seed").is_some_and(|s| !s.as_u64().is_some_and(|i| i<=MAX_SEED)) {
        return Some("invalid seed");
    }
    if req.get("steps").is_some_and(|s| !s.as_u64().is_some_and(|i| (1..=80).contains(&i))) {
        return Some("steps must be in 1–80");
    }
    None
}

// Reject and drain overlong lines without storing them, so a caller can recover.
fn read_bounded(r: &mut impl BufRead) -> io::Result<Option<Option<Vec<u8>>>> {
    let mut bytes = Vec::new();
    let mut over = false;
    loop {
        let chunk = r.fill_buf()?;
        if chunk.is_empty() {
            return Ok(if over {Some(None)} else if !bytes.is_empty() {Some(Some(bytes))} else {None});
        }
        let end = chunk.iter().position(|x| *x==b'\n');
        let n = end.map_or(chunk.len(), |i|i+1);
        if !over {
            over = bytes.len() + n > LINE_LIMIT;
            if !over {bytes.extend_from_slice(&chunk[..n]);}
        }
        r.consume(n);
        if end.is_some() {return Ok(Some(if over {None} else {Some(bytes)}))}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_pins_and_request() {
        assert!(vk_name("Vulkan0") && vk_name("Vulkan12"));
        assert!(!vk_name("cpu") && !vk_name("Vulkan") && !vk_name("Vulkan-1"));
        let mut v = json!({"voice":"fixed","text":"約束です。","seed":314159,"steps":4});
        assert!(validate(v.as_object().unwrap(), false).is_some());
        assert!(validate(v.as_object().unwrap(), true).is_none());
        v["steps"]=json!(81);
        assert!(validate(v.as_object().unwrap(), true).is_some());
    }
    #[test]
    fn bounds_input_and_recovers() {
        let mut payload = vec![b'x';LINE_LIMIT+1];
        payload.extend_from_slice(b"\n{}\n");
        let mut r = BufReader::new(payload.as_slice());
        assert_eq!(read_bounded(&mut r).unwrap(),Some(None));
        assert_eq!(read_bounded(&mut r).unwrap(),Some(Some(b"{}\n".to_vec())));
        assert_eq!(read_bounded(&mut r).unwrap(),None);
    }
}
