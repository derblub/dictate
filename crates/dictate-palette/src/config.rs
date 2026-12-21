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

//! The sections of the configuration file of dictation that the palette reads, read-only and again for every request
//! (plan section 2.4: until block 12 every section has one writer, the daemon, and a change made in the settings window
//! applies at once): `[palette]`, the one switch `[diagnose] enabled` (the intent `diagnose` is offered only then) and
//! `[ai]` through [`dictate_ai::ai_from_value`], the reader that `dictate-text` and `dictate-actions` use too.
//!
//! The types are this program's own, so it does not link the configuration of dictation (plan block 9, proposal 2).
//! Defaults, bounds and messages are those of `dictate-config`; a test of the root package
//! (`tests/palette_config_agreement.rs`) reads sample files with both and compares the result. The other sections and keys
//! of the file are not read (of `[diagnose]` only `enabled`). Errors name the field; they never quote a key, an endpoint
//! or a value of the wrong type.

use dictate_ai::AiCfg;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Default of `palette.project_roots`: the home directory
pub const DEFAULT_ROOT: &str = "~";
/// Default of `palette.project_depth`: repositories up to two levels below a root
pub const DEFAULT_DEPTH: usize = 2;
/// Default of `palette.web_search_url`: DuckDuckGo
pub const DEFAULT_SEARCH_URL: &str = "https://duckduckgo.com/?q={query}";
/// The placeholder in `palette.web_search_url`; the caller replaces it by the percent-encoded search term
pub const QUERY_PLACEHOLDER: &str = "{query}";
/// At most this many `palette.project_roots` (every root costs `stat` calls at each check of the cache)
pub const MAX_ROOTS: usize = 32;
/// Range of `palette.project_depth`: 1 = repositories directly below the root, at most 4 levels
pub const DEPTH_RANGE: (usize, usize) = (1, 4);
/// Default of `palette.timeout_ms`: an intent is a short answer; a local model can need several seconds on its first load
pub const DEFAULT_TIMEOUT_MS: u64 = 8000;
/// Range of `palette.timeout_ms`
pub const TIMEOUT_RANGE: (u64, u64) = (1000, 60_000);
/// At most this many entries in `palette.terminal`, `project_command`, `clipboard_command` and `emoji_command`
pub const MAX_ARGV: usize = 32;
/// At most this many bytes in one entry of those lists
pub const MAX_ARG_BYTES: usize = 1024;

/// What the palette reads of the configuration file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Config {
    pub palette: PaletteCfg,
    pub diagnose: DiagnoseCfg,
    pub ai: AiCfg,
}

/// The one key of `[diagnose]` that the palette reads; the diagnosis reads the rest itself, so unknown keys are not an
/// error here.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct DiagnoseCfg {
    /// The diagnosis is on: the palette offers the intent `diagnose` (off by default)
    pub enabled: bool,
}

/// The section `[palette]`, as `PaletteCfg` of `dictate-config`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PaletteCfg {
    /// Off = every `pal_*` request is answered with [`crate::DISABLED`]; nothing is read or remembered
    pub enabled: bool,
    /// Roots below which Git repositories are searched as projects (absolute, a leading `~` stands for the home
    /// directory); empty = no projects
    pub project_roots: Vec<String>,
    /// How deep below a root the search goes (1 to 4)
    pub project_depth: usize,
    /// Remember how often targets were chosen (`frecency.json` in the state directory, never input text)
    pub frecency: bool,
    /// Search engine of `web_search`: an https address with exactly one `{query}` in the path, the query or the fragment
    pub web_search_url: String,
    /// Model of the AI path (free language to intent); empty = [`AiCfg::effective_model`]. Server, provider and key come
    /// from `[ai]`
    pub model: String,
    /// Time limit of the AI path in milliseconds ([`TIMEOUT_RANGE`])
    pub timeout_ms: u64,
    /// Terminal for programs with `Terminal=true` and for projects: argv up to the command that runs in it; empty =
    /// automatic. Never through a shell ([`PaletteCfg::check_argv`])
    pub terminal: Vec<String>,
    /// Command that "open project" starts in the terminal in the project folder (argv); empty = the user's shell
    pub project_command: Vec<String>,
    /// History of the clipboard (`show_widget clipboard_history`, argv); empty = automatic
    pub clipboard_command: Vec<String>,
    /// Emoji picker (`show_widget emoji`, argv); empty = automatic
    pub emoji_command: Vec<String>,
}

impl Default for PaletteCfg {
    fn default() -> Self {
        PaletteCfg {
            enabled: true,
            project_roots: vec![DEFAULT_ROOT.to_string()],
            project_depth: DEFAULT_DEPTH,
            frecency: true,
            web_search_url: DEFAULT_SEARCH_URL.to_string(),
            model: String::new(),
            timeout_ms: DEFAULT_TIMEOUT_MS,
            terminal: Vec::new(),
            project_command: Vec::new(),
            clipboard_command: Vec::new(),
            emoji_command: Vec::new(),
        }
    }
}

impl PaletteCfg {
    /// Model of the AI path: `palette.model`, empty = [`AiCfg::effective_model`].
    pub fn model_for<'a>(&'a self, ai: &'a AiCfg) -> &'a str {
        match self.model.trim() {
            "" => ai.effective_model(),
            m => m,
        }
    }

    /// The project roots as paths (`~` resolved).
    pub fn root_paths(&self) -> Vec<PathBuf> {
        self.project_roots.iter().map(|r| expand_tilde(r)).collect()
    }

    /// Checks an argv field (`terminal`, `project_command`, `clipboard_command`, `emoji_command`): empty or at most
    /// [`MAX_ARGV`] entries, each non-empty, without control characters, at most [`MAX_ARG_BYTES`]; `argv[0]` is a program
    /// name (no `/`) or an absolute path and does not start with `-`. `Err` is the index of the entry (`None`: the list)
    /// and the message without the field name.
    pub fn check_argv(argv: &[String]) -> Result<(), (Option<usize>, String)> {
        if argv.len() > MAX_ARGV {
            return Err((None, format!("at most {MAX_ARGV} entries, got {}", argv.len())));
        }
        for (i, a) in argv.iter().enumerate() {
            if a.is_empty() {
                return Err((Some(i), "must not be empty".into()));
            }
            if a.chars().any(char::is_control) {
                return Err((Some(i), "must not contain control characters".into()));
            }
            if a.len() > MAX_ARG_BYTES {
                return Err((Some(i), format!("at most {MAX_ARG_BYTES} bytes")));
            }
        }
        if let Some(first) = argv.first() {
            if first.starts_with('-') {
                return Err((Some(0), "must be a program, not an option".into()));
            }
            if first.contains('/') && !first.starts_with('/') {
                return Err((Some(0), format!("must be a program name or an absolute path, got \"{first}\"")));
            }
            // "kitty -e" in one entry: a program name has no white space, every argument stands in its own entry
            if !first.contains('/') && first.contains(char::is_whitespace) {
                return Err((Some(0), "must be one program name; put each argument in its own entry".into()));
            }
            if first.trim() != first {
                return Err((Some(0), "must not start or end with a space".into()));
            }
        }
        Ok(())
    }

    /// Checks a project root: not empty, without control characters, absolute or with `~` at the start.
    pub fn check_root(root: &str) -> Result<(), String> {
        if root.trim().is_empty() {
            return Err("must not be empty".into());
        }
        if root.chars().any(char::is_control) {
            return Err("must not contain control characters".into());
        }
        if !(root.starts_with('/') || root == "~" || root.starts_with("~/")) {
            return Err(format!("must be an absolute path or start with ~/, got \"{root}\""));
        }
        Ok(())
    }

    /// Checks `web_search_url`: https, exactly one `{query}`, and the placeholder is neither in the scheme, the credentials,
    /// the host nor the port (a search term must never decide where the request goes).
    pub fn check_search_url(url: &str) -> Result<(), String> {
        if !url.starts_with("https://") {
            return Err("must start with https://".into());
        }
        let count = url.matches(QUERY_PLACEHOLDER).count();
        if count != 1 {
            return Err(format!("must contain {QUERY_PLACEHOLDER} exactly once, found {count}"));
        }
        // two different insertions: if anything before the path changes, the placeholder stands there
        let with = |s: &str| url::Url::parse(&url.replace(QUERY_PLACEHOLDER, s)).map_err(|e| format!("is not a valid address: {e}"));
        let (a, b) = (with("a")?, with("bb")?);
        let authority =
            |u: &url::Url| (u.scheme().to_string(), u.username().to_string(), u.password().map(str::to_string), u.host_str().map(str::to_string), u.port());
        if authority(&a) != authority(&b) {
            return Err(format!("{QUERY_PLACEHOLDER} must be in the path, the query or the fragment, not in the host"));
        }
        if a.host_str().is_none_or(str::is_empty) {
            return Err("needs a host name".into());
        }
        if !a.username().is_empty() || a.password().is_some() {
            return Err("must not contain a user name or password".into());
        }
        Ok(())
    }
}

/// `~` and `~/…` resolved against the home directory (as `expand_tilde` of `dictate-models`).
pub fn expand_tilde(p: &str) -> PathBuf {
    if p == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from(p));
    }
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(h) = dirs::home_dir() {
            return h.join(rest);
        }
    }
    PathBuf::from(p)
}

impl Config {
    /// Reads `path`. A missing file gives the defaults, as the daemon does with a missing file. Errors name the file
    /// and the field.
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(format!("reading {}: {e}", path.display())),
        };
        Config::from_toml(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// [`Config::load`] on the text of a file.
    pub fn from_toml(text: &str) -> Result<Config, String> {
        // `message()` instead of `Display`: the latter quotes the line of the file
        let doc: toml::Table = toml::from_str(text).map_err(|e| format!("not a valid TOML file ({})", e.message().trim()))?;
        let section = |key: &str| doc.get(key).map(serde_json::to_value).transpose().map_err(|e| format!("{key}: {e}"));
        // the order of dictation: the types of the sections first, then the checks, `[ai]` before `[palette]`
        let (palette, diagnose) = (typed("palette", section("palette")?)?, typed("diagnose", section("diagnose")?)?);
        let c = Config { palette, diagnose, ai: dictate_ai::ai_from_value(section("ai")?)? };
        c.check()?;
        Ok(c)
    }

    /// The checks of `Config::validate` in `dictate-config` for the keys read here, with the same field paths and
    /// messages.
    pub fn check(&self) -> Result<(), String> {
        fn range<T: PartialOrd + std::fmt::Display>(field: &str, v: T, lo: T, hi: T) -> Result<(), String> {
            if v < lo || v > hi {
                return Err(format!("{field}: must be between {lo} and {hi}, got {v}"));
            }
            Ok(())
        }
        let pal = &self.palette;
        range("palette.project_depth", pal.project_depth, DEPTH_RANGE.0, DEPTH_RANGE.1)?;
        if pal.project_roots.len() > MAX_ROOTS {
            return Err(format!("palette.project_roots: at most {MAX_ROOTS} roots, got {}", pal.project_roots.len()));
        }
        for (i, r) in pal.project_roots.iter().enumerate() {
            PaletteCfg::check_root(r).map_err(|m| format!("palette.project_roots[{i}]: {m}"))?;
        }
        PaletteCfg::check_search_url(&pal.web_search_url).map_err(|m| format!("palette.web_search_url: {m}"))?;
        range("palette.timeout_ms", pal.timeout_ms, TIMEOUT_RANGE.0, TIMEOUT_RANGE.1)?;
        if pal.model.chars().any(char::is_control) {
            return Err("palette.model: must not contain control characters".into());
        }
        for (name, argv) in [
            ("terminal", &pal.terminal),
            ("project_command", &pal.project_command),
            ("clipboard_command", &pal.clipboard_command),
            ("emoji_command", &pal.emoji_command),
        ] {
            match PaletteCfg::check_argv(argv) {
                Ok(()) => {}
                Err((Some(i), m)) => return Err(format!("palette.{name}[{i}]: {m}")),
                Err((None, m)) => return Err(format!("palette.{name}: {m}")),
            }
        }
        Ok(())
    }
}

/// A section as type `T` (its defaults when the file has none). The error of serde quotes a value of the wrong type
/// (`invalid type: string "...", expected u64`): an unknown key keeps its name, any other error names only the section.
fn typed<T: DeserializeOwned + Default>(name: &str, v: Option<Value>) -> Result<T, String> {
    let Some(v) = v else { return Ok(T::default()) };
    if !v.is_object() {
        return Err(format!("{name}: must be a table"));
    }
    serde_json::from_value(v).map_err(|e| {
        let msg = e.to_string();
        match msg.strip_prefix("unknown field `").and_then(|rest| rest.split_once('`')) {
            Some((key, _)) if key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => format!("{name}: unknown field `{key}`"),
            _ => format!("{name}: a key has a value of the wrong type (see the settings window or the README for the keys of [{name}])"),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_and_missing_sections_give_the_defaults() {
        assert_eq!(Config::load(Path::new("/nonexistent/dictate/config.toml")).unwrap(), Config::default());
        assert_eq!(Config::from_toml("threads = 8\n[overlay]\nmax_width = 800\n").unwrap(), Config::default());
        let d = Config::default();
        assert!(d.palette.enabled && d.palette.frecency && !d.diagnose.enabled);
        assert_eq!((d.palette.project_roots.as_slice(), d.palette.project_depth, d.palette.timeout_ms), (["~".to_string()].as_slice(), 2, 8000));
    }

    #[test]
    fn only_the_keys_of_the_palette_are_read() {
        let c = Config::from_toml(
            "language = \"en\"\n[palette]\nenabled = false\nmodel = \"m-pal\"\nproject_roots = [\"/a\", \"~/b\"]\nproject_depth = 3\n\
             terminal = [\"kitty\", \"-e\"]\n[diagnose]\nenabled = true\ntimeout_ms = 12\nrounds = 99\n[ai]\nmodel = \"m-ai\"\n[actions]\nmax_chars = 5\n",
        )
        .unwrap();
        assert_eq!((c.palette.enabled, c.palette.model.as_str(), c.palette.project_depth), (false, "m-pal", 3));
        assert_eq!(c.palette.project_roots, ["/a", "~/b"]);
        assert_eq!(c.palette.terminal, ["kitty", "-e"]);
        // the diagnosis checks the rest of its section itself
        assert!(c.diagnose.enabled);
        assert_eq!(c.ai.model, "m-ai");
        assert_eq!(c.palette.model_for(&c.ai), "m-pal");
        assert_eq!(PaletteCfg::default().model_for(&c.ai), "m-ai");
    }

    #[test]
    fn errors_name_the_field_and_quote_no_value_of_the_wrong_type() {
        let e = |s: &str| Config::from_toml(s).unwrap_err();
        assert_eq!(e("[palette]\ntimeout_ms = 999\n"), "palette.timeout_ms: must be between 1000 and 60000, got 999");
        assert_eq!(e("[palette]\nproject_depth = 5\n"), "palette.project_depth: must be between 1 and 4, got 5");
        assert_eq!(e("[palette]\nproject_roots = [\"/a\", \"rel\"]\n"), "palette.project_roots[1]: must be an absolute path or start with ~/, got \"rel\"");
        assert_eq!(e("[palette]\nterminal = [\"-e\"]\n"), "palette.terminal[0]: must be a program, not an option");
        assert_eq!(e("[palette]\nweb_search_url = \"http://x/?q={query}\"\n"), "palette.web_search_url: must start with https://");
        assert_eq!(e("[palette]\nwhat = 1\n"), "palette: unknown field `what`");
        assert!(!e("[palette]\nmodel = 5\n").contains('5'));
        assert!(!e("[diagnose]\nenabled = \"value_in_file\"\n").contains("value_in_file"));
        assert!(e("[ai]\ntimeout_ms = 5\n").starts_with("ai.timeout_ms: "));
        assert!(!e("[palette\nmodel = \"value_in_file\"").contains("value_in_file"));
    }

    #[test]
    fn the_search_address_cannot_be_steered_by_the_search_term() {
        for bad in [
            "https://{query}.example/",
            "https://user:{query}@example/",
            "https://example.org:{query}/",
            "https://example.org/{query}/{query}",
            "https:///?q={query}",
        ] {
            assert!(PaletteCfg::check_search_url(bad).is_err(), "{bad}");
        }
        for good in [DEFAULT_SEARCH_URL, "https://example.org/search/{query}", "https://example.org/#{query}"] {
            assert!(PaletteCfg::check_search_url(good).is_ok(), "{good}");
        }
    }

    #[test]
    fn the_roots_resolve_the_tilde_against_the_home_directory() {
        let c = PaletteCfg { project_roots: vec!["~".into(), "~/src".into(), "/srv/git".into()], ..PaletteCfg::default() };
        let home = dirs::home_dir().unwrap();
        assert_eq!(c.root_paths(), [home.clone(), home.join("src"), PathBuf::from("/srv/git")]);
    }
}
