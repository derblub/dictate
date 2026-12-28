// Copyright (C) 2026 Daniel Kurdoghlian
// Pushing Pixels, Vienna <https://pushingpixels.at>
//
// This program is free software; you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free
// Software Foundation; either version 3 of the License, or (at your option)
// any later version.
//
// This program is distributed in the hope that it will be useful, but
// WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY
// or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU General Public License
// for more details.
//
// You should have received a copy of the GNU General Public License along
// with this program; if not, see <https://www.gnu.org/licenses>.
//
// Additional permission under GNU GPL version 3 section 7
//
// If you modify this Program, or any covered work, by linking or combining
// it with NVIDIA CUDA (the libraries of the NVIDIA CUDA Toolkit, such as
// libcudart, libcublas and libcublasLt, and the CUDA driver library libcuda
// of the NVIDIA driver) (or a modified version of that library), containing
// parts covered by the terms of the NVIDIA CUDA Toolkit End User License
// Agreement or the NVIDIA Driver License Agreement, the licensors of this
// Program grant you additional permission to convey the resulting work.

//! No message about the configuration contains what stands in it: an API key pasted in the wrong place would otherwise end
//! up in a reply, in the journal or in a screenshot. The tests put an invented key into every field, under every name and
//! into broken lines, and read the result with all five programs, from the old file and from the new ones. A key can also stand
//! where any text is valid, such as the name of a model: then the programs work with it, and neither their log at any
//! level nor the error of a reply may have it.

mod daemon_common;
mod mock_http;

use dictate::config::{Config, ConfigError};
use dictate_config_files::{ConfigSet, File};
use mock_http::{Mock, Resp};
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use toml::{Table, Value};

const MARK: &str = "KEYMARKER";
/// An invented key, and one with the marks that messages use to separate a value from their own text
const KEYS: [&str; 2] = [concat!("sk", "-KEYMARKER0123456789abcdefghijklmnop"), "KEYMARKER1`, expected \"KEYMARKER2\", expected KEYMARKER3: KEYMARKER4"];

/// A key without a known beginning: as the name of a model it cannot be told from one, so it is still sent
const SENT: &str = "KEYMARKER0123456789abcdefghijklmnop";

/// Reads the set at `base` with every program: the messages of those that refuse it.
fn messages(base: &Path) -> Vec<(&'static str, String)> {
    let dictation = Config::load(Some(base)).err().map(|e| {
        let field = e.downcast_ref::<ConfigError>().map(|c| c.field.clone()).unwrap_or_default();
        // `{:?}` is what a start that fails prints
        format!("{field} | {e:#} | {e:?}")
    });
    [
        ("dictation", dictation),
        ("text", dictate_text::config::load(base).err()),
        ("actions", dictate_actions::config::Config::load(base).err()),
        ("palette", dictate_palette::config::Config::load(base).err()),
        ("diagnose", dictate_diagnose::config::Config::load(base).err()),
    ]
    .into_iter()
    .filter_map(|(who, e)| Some((who, e?)))
    .collect()
}

/// A valid configuration with an entry in every list and every table.
fn full() -> Table {
    let mut t: Table = toml::from_str(&toml::to_string(&Config::default().to_json()).unwrap()).unwrap();
    let more: Table = toml::from_str(
        "[ai.mode_models]\nclean = \"m\"\n[vocabulary]\nterms = [\"term\"]\n[vocabulary.replacements]\na = \"b\"\n\
         [[profiles]]\nname = \"mail\"\nmatch_class = [\"mail\"]\nai_mode = \"clean\"\n[[diagnose.ping_targets]]\nname = \"nas\"\naddress = \"nas.lan\"\n",
    )
    .unwrap();
    fn merge(t: &mut Table, more: Table) {
        for (k, v) in more {
            match (t.get_mut(&k), v) {
                (Some(Value::Table(old)), Value::Table(new)) => merge(old, new),
                (_, v) => drop(t.insert(k, v)),
            }
        }
    }
    merge(&mut t, more);
    t
}

/// Every place of `v`, as the steps that lead to it.
fn places(v: &Value, at: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    let children: Vec<(String, &Value)> = match v {
        Value::Table(t) => t.iter().map(|(k, v)| (k.clone(), v)).collect(),
        Value::Array(a) => a.iter().enumerate().map(|(i, v)| (i.to_string(), v)).collect(),
        _ => Vec::new(),
    };
    for (step, child) in children {
        at.push(step);
        out.push(at.clone());
        places(child, at, out);
        at.pop();
    }
}

fn at<'a>(v: &'a mut Value, place: &[String]) -> &'a mut Value {
    place.iter().fold(v, |v, step| match v {
        Value::Table(t) => t.get_mut(step).unwrap(),
        Value::Array(a) => &mut a[step.parse::<usize>().unwrap()],
        _ => unreachable!(),
    })
}

/// Every configuration that has the key pasted in one wrong place: instead of a value, as a further entry or as a name.
fn pasted(key: &str) -> Vec<(String, Table)> {
    pasted_in(&full(), key)
}

/// [`pasted`] for the configuration `full`.
fn pasted_in(full: &Table, key: &str) -> Vec<(String, Table)> {
    let (full, mut all) = (Value::Table(full.clone()), Vec::new());
    places(&full, &mut Vec::new(), &mut all);
    all.push(Vec::new());
    let mut out = Vec::new();
    for place in all {
        let mut add = |how: &str, change: &dyn Fn(&mut Value)| {
            let mut v = full.clone();
            change(at(&mut v, &place));
            if let Value::Table(t) = v {
                out.push((format!("{} {how}", place.join(".")), t));
            }
        };
        let text = || Value::String(key.into());
        add("is the key", &|v| *v = text());
        add("is a list with the key", &|v| *v = Value::Array(vec![text()]));
        add("is a table with the key", &|v| *v = Value::Table(Table::from_iter([(key.to_string(), text())])));
        add("has the key as a name", &|v| {
            if let Value::Table(t) = v {
                t.insert(key.into(), Value::String(String::new()));
            }
        });
        add("has the key as a further entry", &|v| {
            if let Value::Array(a) = v {
                a.push(text());
            }
        });
    }
    out
}

#[test]
fn a_key_pasted_in_a_wrong_place_is_in_no_message() {
    let dir = daemon_common::temp_dir();
    let (mut refused, mut leaks) = (std::collections::BTreeMap::new(), Vec::new());
    let mut check = |what: &str, found: Vec<(&'static str, String)>| {
        for (who, e) in found {
            *refused.entry(who).or_insert(0) += 1;
            if e.contains(MARK) {
                leaks.push(format!("{who}: {what}: {e}"));
            }
        }
    };
    for key in KEYS {
        for (i, (what, doc)) in pasted(key).into_iter().enumerate() {
            let base = dir.path().join(format!("{}-{i}", key.len())).join("config.toml");
            std::fs::create_dir_all(base.parent().unwrap()).unwrap();
            std::fs::write(&base, toml::to_string(&doc).unwrap()).unwrap();
            check(&what, messages(&base));
            // a request of the settings window: the same values without a file
            let asked = Config::from_value(serde_json::to_value(&doc).unwrap()).and_then(|c| c.validate_new());
            check(&what, asked.err().map(|e| ("set_config", format!("{} | {e}", e.field))).into_iter().collect());
            // and the new files
            let set = ConfigSet::of(&base);
            let seeds: Vec<_> = File::ALL.into_iter().map(|f| (f, set.seed(f))).collect();
            for (f, seed) in seeds {
                match seed {
                    Ok(t) => std::fs::write(set.path(f).unwrap(), toml::to_string(&t).unwrap()).unwrap(),
                    Err(e) => check(&what, vec![("seed", e)]),
                }
            }
            check(&what, messages(&base).into_iter().map(|(_, e)| ("new files", e)).collect());
            std::fs::remove_dir_all(base.parent().unwrap()).unwrap();
        }
    }
    assert!(leaks.is_empty(), "{} messages contain the key, the first ones:\n{}", leaks.len(), leaks[..leaks.len().min(12)].join("\n"));
    // the sweep reaches the checks of every program
    assert!(refused.len() == 8 && refused.values().all(|n| *n > 10), "{refused:?}");
}

/// Lines that are no TOML, with the key in them. The message says where to look, not what stands there.
#[test]
fn a_broken_line_is_named_by_its_number_only() {
    let key = KEYS[0];
    let broken = [
        format!("api_key = \"{key}"),
        format!("api_key = {key}"),
        format!("api_key = '{key}"),
        format!("api_key = \"\\q{key}\""),
        format!("api_key = \"\"\"{key}"),
        format!("api_key {key}"),
        format!("{key} = = 1"),
        format!("\"{key}\" = 1\n\"{key}\" = 2"),
        format!("[{key}"),
        format!("[[{key}]]\n[{key}]"),
        format!("x = {{ {key} = 1, {key} = 2 }}"),
        format!("x = [{key}"),
        format!("x = 1{key}"),
        key.to_string(),
    ];
    let dir = daemon_common::temp_dir();
    let base = dir.path().join("config.toml");
    let set = ConfigSet::of(&base);
    for line in &broken {
        std::fs::write(&base, format!("# a comment\n{line}\n")).unwrap();
        let found = messages(&base);
        assert_eq!(found.len(), 5, "{line}: {found:?}");
        assert!(found.iter().all(|(_, e)| !e.contains(MARK) && e.contains("config.toml: not a valid TOML file (")), "{line}: {found:?}");
        assert!(found[0].1.contains("(line 2: ") || found[0].1.contains("(line 3: "), "{line}: {found:?}");
        // saving over a file that was broken by hand meanwhile
        let e = format!("{:#}", Config::default().save(&base).unwrap_err());
        assert!(!e.contains(MARK) && e.contains("not a valid TOML file (line "), "{line}: {e}");
        std::fs::write(&base, "").unwrap();

        for f in File::ALL {
            let path = set.path(f).unwrap();
            std::fs::write(&path, format!("schema_version = 2\n{line}\n")).unwrap();
            let found = messages(&base);
            assert!(!found.is_empty() && found.iter().all(|(_, e)| !e.contains(MARK) && e.contains(f.name())), "{line}: {found:?}");
            std::fs::remove_file(&path).unwrap();
        }
    }
}

static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());

struct LogWriter;

impl Write for LogWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        LOG.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Every level of the log of all programs, which run in this process
fn capture_logs() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let sub = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_ansi(false).with_writer(|| LogWriter).finish();
        tracing::subscriber::set_global_default(sub).expect("no other subscriber in this test binary");
    });
}

/// A server for all three protocols. While `refuses` is set it answers with an error that repeats the model, as real
/// servers do; otherwise it first refuses what a client can do without, so that the client falls back and says so.
fn ai_server(refuses: Arc<AtomicBool>) -> Mock {
    Mock::start(move |req| {
        // the list of models has no body
        let b = if req.body.is_empty() { json!({}) } else { req.json() };
        if refuses.load(Ordering::SeqCst) {
            let sent = req.header("x-api-key").or(req.header("authorization"));
            return Resp::status(404, json!({"error": {"message": format!("model {} not found for {sent:?}", b["model"])}}));
        }
        if req.method == "GET" {
            return Resp::ok(json!({"models": [{"name": "m"}], "data": [{"id": "m"}]}));
        }
        let refused = |why: &str| Resp::status(400, json!({"error": {"message": why}}));
        if req.path.contains("/messages") {
            return match (b["thinking"].is_object(), b["tools"][0]["strict"].is_boolean()) {
                (true, _) => refused("thinking is not supported"),
                (_, true) => refused("strict is not supported"),
                _ => Resp::ok(json!({"content": [{"type": "text", "text": "Good."}], "stop_reason": "end_turn"})),
            };
        }
        if req.path.contains("/chat/completions") {
            return match b["max_tokens"].is_number() {
                true => refused("use max_completion_tokens"),
                false => Resp::ok(json!({"choices": [{"message": {"content": "Good."}, "finish_reason": "stop"}]})),
            };
        }
        // what the palette and the diagnosis can use; the other programs take any text
        let content = match (req.body.contains("\"launch_app\""), req.body.contains("\"findings\"")) {
            (true, _) => {
                let mut v = serde_json::Map::new();
                for k in dictate_palette::ai::flat_schema()["properties"].as_object().unwrap().keys() {
                    v.insert(k.clone(), json!(null));
                }
                v.insert("intent".into(), json!("launch_app"));
                v.insert("query".into(), json!("nothing of that name"));
                serde_json::Value::Object(v).to_string()
            }
            (_, true) => json!({"findings": [], "checks": [], "notes": "Nothing."}).to_string(),
            _ => "Good.".to_string(),
        };
        Resp::ok(json!({"message": {"role": "assistant", "content": content}, "done_reason": "stop"}))
    })
}

/// The four tools on one configuration file, and dictation on its own copy.
struct Programs {
    base: PathBuf,
    socks: [PathBuf; 4],
    daemon: daemon_common::Harness,
    _text: dictate_text::server::Running,
    _actions: dictate_actions::server::Running,
    _palette: dictate_palette::server::Running,
    _diagnose: dictate_diagnose::server::Running,
}

impl Programs {
    fn start(dir: &Path) -> Programs {
        let base = dir.join("cfg/config.toml");
        for sub in ["cfg", "proc", "home", "run", "bin", "share"] {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir.join(sub)).unwrap();
        }
        std::fs::write(dir.join("proc/version"), "Linux version 7.2.14-fixture\n").unwrap();
        std::fs::write(&base, "").unwrap();
        let socks = ["text", "actions", "palette", "diagnose"].map(|n| {
            std::fs::DirBuilder::new().mode(0o700).create(dir.join(format!("{n}-run"))).unwrap();
            dir.join(format!("{n}-run/{n}.sock"))
        });
        let mut palette = dictate_palette::server::Options::new(base.clone(), dir.join("state/dictate-palette"));
        palette.desktop = Some(dictate_palette::sources::DesktopEnv { data_home: None, data_dirs: vec![dir.join("share")], ..Default::default() });
        let root = dir.to_path_buf();
        let deps = dictate_diagnose::service::DiagDeps {
            context: Arc::new(move |_| {
                let env = dictate_diagnose::ProbeEnv::system()
                    .with_bin_dir(root.join("bin"))?
                    .with_home(Some(root.join("home")))?
                    .with_runtime_dir(Some(root.join("run")))?;
                Ok(dictate_diagnose::probes::ProbeContext {
                    env,
                    paths: dictate_diagnose::probes::ProbePaths::rooted(root.clone(), root.join("home"), None)?,
                    clock: dictate_diagnose::probes::Clock::system(),
                    ping_targets: Vec::new(),
                    sample_interval: Duration::from_millis(20),
                })
            }),
            ..dictate_diagnose::service::DiagDeps::unavailable()
        };
        Programs {
            _text: dictate_text::server::Running::start(&socks[0], dictate_text::server::Options::new(base.clone())).unwrap(),
            _actions: dictate_actions::server::Running::start(&socks[1], dictate_actions::server::Options::new(base.clone())).unwrap(),
            _palette: dictate_palette::server::Running::start(&socks[2], palette).unwrap(),
            _diagnose: dictate_diagnose::server::Running::start(&socks[3], dictate_diagnose::server::Options::new(base.clone(), deps)).unwrap(),
            daemon: {
                let h = daemon_common::Harness::start_with_file(daemon_common::quick_cfg());
                std::fs::create_dir_all(h.cfg_path.as_ref().unwrap().parent().unwrap()).unwrap();
                h
            },
            base,
            socks,
        }
    }

    /// The last line of the answer of tool number `tool`; an error goes into `errors`.
    fn ask(&self, tool: usize, request: serde_json::Value, errors: &mut Vec<String>) -> serde_json::Value {
        let mut s = UnixStream::connect(&self.socks[tool]).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        writeln!(s, "{request}").unwrap();
        let last = BufReader::new(s).lines().map(|l| serde_json::from_str::<serde_json::Value>(&l.unwrap()).unwrap()).find(|v| v.get("ok").is_some());
        let r = last.unwrap_or_else(|| panic!("no answer to {request}"));
        if r["ok"] != true {
            errors.push(format!("{} {r}", request["cmd"]));
        }
        r
    }

    /// Everything a user can do that needs the configuration, with the file `text`: the errors of the replies.
    fn work(&self, text: &str, mode: &str) -> Vec<String> {
        std::fs::write(&self.base, text).unwrap();
        let mut errors = Vec::new();
        self.ask(0, json!({"cmd": "rewrite", "mode": mode, "text": "hello world"}), &mut errors);
        self.ask(0, json!({"cmd": "ai_test", "mode": mode, "text": "hello world"}), &mut errors);
        let models = self.ask(0, json!({"cmd": "ai_models"}), &mut errors);
        // a server that refuses is no error with Anthropic: a fixed list, and the reason as a note
        errors.extend(models["note"].as_str().filter(|n| n.contains(MARK)).map(str::to_string));
        let g = self.ask(1, json!({"cmd": "act_grab", "text": "hello world", "app": "firefox"}), &mut errors);
        for action in ["explain".to_string(), format!("mode:{mode}")] {
            self.ask(1, json!({"cmd": "act_run", "id": g["id"], "action": action}), &mut errors);
        }
        self.ask(2, json!({"cmd": "pal_ask", "input": "something"}), &mut errors);
        let c = self.ask(3, json!({"cmd": "diag_collect", "profile": "last_crash", "skip": [0, 1, 2, 3, 4, 5, 6]}), &mut errors);
        self.ask(3, json!({"cmd": "diag_send", "id": c["id"], "preview": c["preview"]}), &mut errors);
        std::fs::write(self.daemon.cfg_path.as_ref().unwrap(), text).unwrap();
        let r = self.daemon.req(r#"{"cmd":"reload"}"#);
        if r["ok"] != true {
            errors.push(format!("reload {r}"));
        }
        errors
    }
}

/// `ai.toml` was written once and is gone: every program says so, and nothing goes to the provider of the old file, which may
/// be a cloud. What needs no AI goes on.
#[test]
fn a_lost_ai_file_turns_the_ai_off() {
    let dir = daemon_common::temp_dir();
    let no = || Arc::new(AtomicBool::new(false));
    let (old, new) = (ai_server(no()), ai_server(no()));
    let programs = Programs::start(dir.path());
    let set = ConfigSet::of(&programs.base);
    let text = format!(
        "[features]\nai = true\nactions = true\n[palette]\nproject_roots = [\"{}\"]\n[diagnose]\nenabled = true\n[ai]\nendpoint = \"{}\"\nmodel = \"m\"\n",
        dir.path().join("home").display(),
        old.url
    );
    // the server names a program that does not exist, so this error comes after its answer
    let answered = [r#""pal_ask" {"error":"No match for an application","ok":false}"#];
    assert_eq!(programs.work(&text, "clean"), answered);
    let before = old.requests().len();
    assert!(before >= 5, "every program asks the old server: {before}");

    // as the window of a tool does it: one key in the file as it is, or as it starts
    let change = |key: &str, value: &str| {
        set.update(
            File::Ai,
            |doc| {
                let others: String = doc.to_string().lines().filter(|l| !l.starts_with(&format!("{key} ="))).map(|l| format!("{l}\n")).collect();
                *doc = format!("{others}{key} = \"{value}\"\n").parse().unwrap();
                Ok(())
            },
            |_| Ok(()),
        )
        .unwrap();
    };
    change("endpoint", &new.url);
    let split = |f: File| std::fs::write(set.path(f).unwrap(), toml::to_string(&set.seed(f).unwrap()).unwrap()).unwrap();
    for own_file in [false, true] {
        if own_file {
            split(File::Dictate);
        }
        assert_eq!(programs.work(&text, "clean"), answered);
        let asked = new.requests().len();
        assert!(asked >= 5 && old.requests().len() == before, "every program asks the new server: {asked}");
        std::fs::remove_file(set.path(File::Ai).unwrap()).unwrap();
        let errors = programs.work(&text, "clean");
        assert_eq!((old.requests().len(), new.requests().len()), (before, asked), "nothing goes out");
        for cmd in ["rewrite", "ai_test", "ai_models", "act_grab", "pal_ask", "diag_send"] {
            let e = errors.iter().find(|e| e.starts_with(&format!("\"{cmd}\""))).unwrap_or_else(|| panic!("{cmd}: {errors:?}"));
            assert!(e.contains("ai.toml is missing"), "{e}");
        }
        assert!(!errors.iter().any(|e| e.starts_with("\"diag_collect\"")), "the report needs no AI: {errors:?}");
        let mut none = Vec::new();
        programs.ask(2, json!({"cmd": "pal_resolve", "input": "something"}), &mut none);
        assert_eq!(none, [""; 0], "the palette itself needs no AI");
        assert!(Config::load(Some(&programs.base)).unwrap().ai.endpoint.is_empty(), "dictation does not see the old section either");
        // the first change afterwards starts from nothing of the old file
        change("endpoint", &new.url);
        assert!(!std::fs::read_to_string(set.path(File::Ai).unwrap()).unwrap().contains(&old.url));
        change("model", "m");
    }
}

/// The journal says at the start of dictation why AI is off, before anybody dictates or asks.
#[test]
fn a_start_with_a_lost_ai_file_says_so_in_the_log() {
    capture_logs();
    for ai in [true, false] {
        let dir = daemon_common::temp_dir();
        let base = dir.path().join("config.toml");
        std::fs::write(&base, format!("[features]\nai = {ai}\n")).unwrap();
        let set = ConfigSet::of(&base);
        set.update(File::Ai, |_| Ok(()), |_| Ok(())).unwrap();
        let lost = set.path(File::Ai).unwrap();
        std::fs::remove_file(&lost).unwrap();
        drop(daemon_common::Harness::start_at(&base));
        // the path is that of this test, so no other one can have written the line
        let log = String::from_utf8_lossy(&LOG.lock().unwrap()).to_string();
        let said = log.lines().filter(|l| l.contains("WARN") && l.contains(&format!("AI is off: {} is missing", lost.display()))).count();
        assert_eq!(said, usize::from(ai), "AI switched on: {ai}");
    }
}

/// The key in every place where the programs accept it, and where they do not: they work with that configuration, against a
/// server that refuses with the name of the model and the key it got in its text and against one that answers.
#[test]
fn a_key_in_the_configuration_is_in_no_log_and_in_no_error_of_a_reply() {
    capture_logs();
    let dir = daemon_common::temp_dir();
    let refuses = Arc::new(AtomicBool::new(false));
    let server = ai_server(refuses.clone());
    let programs = Programs::start(dir.path());
    let key = KEYS[0];
    let mut leaks = Vec::new();
    let mut seen = 0;
    let mut check = |what: &str, mut v: Value, mode: &str| {
        // never the server of a preset, never the home directory of the user
        if let Some(e) = v.get_mut("ai").and_then(|ai| ai.get_mut("endpoint")).filter(|e| e.as_str().is_some_and(|e| !e.contains(MARK))) {
            *e = Value::String(server.url.clone());
        }
        let text = toml::to_string(&v).unwrap();
        for refusing in [true, false] {
            refuses.store(refusing, Ordering::SeqCst);
            leaks.extend(programs.work(&text, mode).into_iter().filter(|e| e.contains(MARK)).map(|e| format!("{what}: {e}")));
        }
        let log = String::from_utf8_lossy(&LOG.lock().unwrap()[seen..]).to_string();
        seen += log.len();
        leaks.extend(log.lines().filter(|l| l.contains(MARK)).map(|l| format!("{what}: log: {l}")));
    };

    let mut on = full();
    for (section, k) in [("features", "actions"), ("features", "ai"), ("palette", "enabled"), ("diagnose", "enabled")] {
        on[section].as_table_mut().unwrap().insert(k.into(), Value::Boolean(true));
    }
    on["palette"]["project_roots"] = Value::Array(vec![Value::String(dir.path().join("home").display().to_string())]);
    on["ai"]["model"] = Value::String("m".into());
    for (what, t) in pasted_in(&on, key) {
        // the speech model and the microphone are named in the log of dictation on purpose: both are chosen from a list
        if !["model ", "vad_model ", "source ", "profiles.0.model "].iter().any(|p| what.starts_with(p)) {
            check(&what, Value::Table(t), "clean");
        }
    }
    // a mode with the key as its name, in use
    let mut t = on.clone();
    t["ai"]["modes"].as_table_mut().unwrap().insert(key.into(), Value::String("Correct it.".into()));
    check("the name of the mode in use", Value::Table(t), key);
    // the key as the model of every program and in the file for it, with every protocol
    let key_file = dir.path().join("key");
    std::fs::write(&key_file, key).unwrap();
    std::fs::set_permissions(&key_file, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    for (preset, provider) in [("custom", "openai"), ("custom", "anthropic"), ("custom", "ollama")] {
        let mut t = on.clone();
        t["ai"]["preset"] = Value::String(preset.into());
        t["ai"]["provider"] = Value::String(provider.into());
        t["ai"]["api_key_file"] = Value::String(key_file.display().to_string());
        t["ai"]["mode_models"].as_table_mut().unwrap().clear();
        // the first one is refused before anything is sent; the server quotes the last one with escapes, as many servers do
        for key in [KEYS[0], SENT, KEYS[1]] {
            t["ai"]["model"] = Value::String(key.into());
            check(&format!("the model with {provider}"), Value::Table(t.clone()), "clean");
        }
    }

    // a dictation with the key in everything that is free text there: profile, mode, words and prompts
    let mut c = daemon_common::quick_cfg();
    c.features.ai = true;
    c.ai.endpoint = server.url.clone();
    c.ai.model = SENT.into();
    c.ai.modes.insert(key.into(), format!("Correct it. {key}"));
    c.ai.default_mode = key.into();
    c.initial_prompt = key.into();
    c.blocklist.push(key.into());
    c.vocabulary.terms.push(key.into());
    c.vocabulary.replacements.insert(key.into(), key.into());
    c.profiles = vec![dictate::config::ProfileCfg { name: key.into(), match_class: vec!["kitty".into()], ai_mode: key.into(), ..Default::default() }];
    let h = daemon_common::Harness::start(c);
    h.wait_state("idle");
    let mut s = h.subscribe();
    for refusing in [true, false] {
        refuses.store(refusing, Ordering::SeqCst);
        let asked = server.requests().len();
        *h.ctl.finish_text.lock().unwrap() = Some("hello world".into());
        assert_eq!(h.req(r#"{"cmd":"start","app":"kitty"}"#)["ok"], true);
        h.wait_state("listening");
        h.cmd("stop");
        let events = s.until(|e| matches!(e, dictate::protocol::Event::Final { .. }));
        assert!(server.requests()[asked..].iter().any(|r| r.body.contains(MARK)), "the mode of the profile is in use: {events:?}");
        for e in &events {
            if let dictate::protocol::Event::Error { msg, .. } = e {
                assert!(!msg.contains(MARK), "{msg}");
            }
        }
        h.wait_state("idle");
    }
    drop(h);

    // the key in place of the path of its file, also one that begins like a path
    for key in [key, "/KEYMARKER+0123456789/abcdefghijklmnop==", "~/KEYMARKER+0123456789"] {
        let mut t = on.clone();
        t["ai"]["preset"] = Value::String("custom".into());
        t["ai"]["provider"] = Value::String("openai".into());
        t["ai"]["api_key_file"] = Value::String(key.into());
        check("the key in place of its file", Value::Table(t), "clean");
    }

    let log = String::from_utf8_lossy(&LOG.lock().unwrap()).to_string();
    // the capture is not empty: every program wrote the lines that could name something of the configuration
    for line in [
        "final: ",
        "rewrite done",
        "act run explain",
        "act run mode:clean",
        "launch_app without target",
        "0 findings, 0 checks",
        "needs thinking setting",
        "needs tool setting",
        "needs max_completion_tokens",
    ] {
        assert!(log.contains(line), "the capture has no line with {line:?}");
    }
    // also what was written after the last answer to a configuration
    leaks.extend(log.lines().filter(|l| l.contains(MARK)).map(|l| format!("the whole log: {l}")));
    leaks.sort();
    leaks.dedup();
    let dump = Path::new(env!("CARGO_TARGET_TMPDIR")).join("config_messages_leaks.txt");
    std::fs::write(&dump, leaks.join("\n")).unwrap();
    assert!(leaks.is_empty(), "{} messages contain the key ({}), the first ones:\n{}", leaks.len(), dump.display(), leaks[..leaks.len().min(12)].join("\n"));
}

/// Every program names the place of a mistake in the old file: the line where the file is no TOML, the field where a value
/// is wrong, in the words of dictation.
#[test]
fn every_program_names_the_line_or_the_field_in_the_old_file() {
    let dir = daemon_common::temp_dir();
    let base = dir.path().join("config.toml");
    let found = |text: &str| {
        std::fs::write(&base, text).unwrap();
        messages(&base)
    };
    let all = found("[ai]\n\nprovider = \"\n");
    assert!(all.len() == 5 && all.iter().all(|(_, e)| e.contains("config.toml: not a valid TOML file (line 3: ")), "{all:?}");
    for (text, programs, message) in [
        ("[ai]\ntimeout_ms = \"x\"\n", 5, "ai.timeout_ms: invalid type: string, expected u64"),
        ("[ai.modes]\nclean = 1\n", 5, "ai.modes.clean: invalid type: integer, expected a string"),
        ("[actions]\nterminal_classes = [\"a\", 1]\n", 2, "actions.terminal_classes[1]: invalid type: integer, expected a string"),
        ("[palette]\nenabled = \"x\"\n", 3, "palette.enabled: invalid type: string, expected a boolean"),
        ("[[diagnose.ping_targets]]\nname = 1\n", 2, "diagnose.ping_targets[0].name: invalid type: integer, expected a string"),
    ] {
        let all = found(text);
        assert_eq!(all.len(), programs, "{text}: {all:?}");
        assert!(all.iter().all(|(_, e)| e.contains(&format!("config.toml: {message}"))), "{text}: {all:?}");
    }
}

/// The user chooses the names in these tables: a mode is named as before, any other entry by its table and its line. What stands
/// there is a personal word, or a short key that looks like a name.
#[test]
fn a_wrong_value_under_a_name_of_the_user_names_the_line() {
    let dir = daemon_common::temp_dir();
    let base = dir.path().join("config.toml");
    let set = ConfigSet::of(&base);
    for name in ["0123456789abcdef", "Frau Example"] {
        for (table, file, own, shown) in [
            ("vocabulary.replacements", File::Dictate, "vocabulary.replacements", false),
            ("actions.prompts", File::Actions, "prompts", false),
            ("ai.modes", File::Ai, "modes", true),
            ("ai.mode_models", File::Ai, "mode_models", true),
        ] {
            for value in ["1", "[]", "{ a = 1 }"] {
                for new in [false, true] {
                    std::fs::write(&base, format!("[{table}]\n\"{name}\" = {value}\n")).unwrap();
                    if new {
                        std::fs::write(&base, "").unwrap();
                        std::fs::write(set.path(file).unwrap(), format!("schema_version = 2\n[{own}]\n\"{name}\" = {value}\n")).unwrap();
                    }
                    let all = messages(&base);
                    let _ = std::fs::remove_file(set.path(file).unwrap());
                    assert!(!all.is_empty(), "{table}, {new}");
                    let place = if shown {
                        format!("{table}.{name}: invalid type: ")
                    } else {
                        format!("{table}: the entry in line {}: invalid type: ", 2 + usize::from(new))
                    };
                    for (who, e) in all {
                        assert!(e.contains(&place) && (shown || !e.contains(name)), "{who}: {e}");
                    }
                }
            }
        }
        // not even a line that is no TOML, or one that is there twice
        for line in [format!("\"{name}\" = "), format!("\"{name}\" = \"a\"\n\"{name}\" = \"b\""), format!("{name} = {name}")] {
            std::fs::write(&base, format!("[vocabulary.replacements]\n{line}\n")).unwrap();
            let all = messages(&base);
            assert!(all.len() == 5 && all.iter().all(|(_, e)| !e.contains(name) && e.contains("(line ")), "{all:?}");
        }
    }
}

/// A key that no program knows: its section, its line and the setting that was meant, never the name as it stands in the file.
#[test]
fn an_unknown_setting_is_named_by_its_section_and_line() {
    let dir = daemon_common::temp_dir();
    let base = dir.path().join("config.toml");
    let set = ConfigSet::of(&base);
    let check = |file: Option<File>, text: &str, programs: usize, message: &str| {
        let path = file.map_or_else(|| base.clone(), |f| set.path(f).unwrap());
        std::fs::write(&base, "").unwrap();
        std::fs::write(&path, text).unwrap();
        let all = messages(&base);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(all.len(), programs, "{text}: {all:?}");
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        for (who, e) in &all {
            // without the field and the chain that `messages` adds for dictation
            let e = e.split(" | ").nth(1).unwrap_or(e);
            let (file, e) = e.split_once(": ").unwrap();
            assert!(file.ends_with(&name) && e.starts_with(message), "{who}, {text}: {file}: {e}");
        }
    };
    let modle = "unknown setting (line 3), did you mean `model`?";
    check(None, "[ai]\n\nmodle = \"m\"\n", 5, &format!("ai: {modle}"));
    // dictate-actions reads single keys of [palette] and leaves the others to their owner
    check(None, "[palette]\n\nmodle = \"m\"\n", 2, &format!("palette: {modle}"));
    check(None, "\n\nmodle = \"m\"\n", 1, modle);
    check(None, "[ai]\nzzzzzz = 1\n", 5, "ai: unknown setting (line 2), expected one of `preset`, ");
    check(None, "ai.timeout = 1\n", 5, "ai: unknown setting (line 1), did you mean `timeout_ms`?");
    check(None, "x = 1\n[overlay]\n", 1, "unknown setting (line 1), expected one of `model`, ");
    check(
        None,
        "[[profiles]]\nname = \"a\"\n[[profiles]]\nname = \"b\"\nAI-Mode = \"\"\n",
        1,
        "profiles[1]: unknown setting (line 5), did you mean `ai_mode`?",
    );
    check(None, "[[diagnose.ping_targets]]\nname = \"a\"\nadress = \"b\"\n", 2, "diagnose.ping_targets[0]: unknown setting (line 3), did you mean `address`?");
    check(None, "[actions.prompts]\nexplan = \"a\"\n", 2, "actions.prompts: unknown action (line 2), did you mean `explain`?");
    // the new files have another shape
    check(Some(File::Dictate), "schema_version = 2\n[typing]\ndelay = 1\n", 1, "typing: unknown setting (line 3), did you mean `delay_ms`?");
    // Dictation reports ai_off instead of refusing the whole configuration.
    check(Some(File::Ai), "schema_version = 2\nmodle = \"m\"\n", 4, "ai: unknown setting (line 2), did you mean `model`?");
    check(Some(File::Actions), "schema_version = 2\n\n\nsecret = \"block\"\n", 1, "actions: unknown setting (line 4), did you mean `secrets`?");
    check(Some(File::Palette), "schema_version = 2\nfrequency = true\n", 1, "palette: unknown setting (line 2), did you mean `frecency`?");
    check(
        Some(File::Diagnose),
        "schema_version = 2\n[[ping_targets]]\nnam = \"a\"\n",
        1,
        "diagnose.ping_targets[0]: unknown setting (line 3), did you mean `name`?",
    );
}
