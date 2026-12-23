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

//! The reader of `dictate-palette` (`dictate_palette::config`, the program's own types, plan block 9, proposal 2) against
//! the configuration of dictation (`dictate-config`) on sample files: the same values for every key the program reads,
//! defaults and bounds included, and an error on the same field where dictation refuses a file. A key added to `[palette]`
//! in `dictate-config` without the program fails `the_full_file_reads_the_same` (both deny unknown keys). The program reads
//! `[diagnose]` for `enabled` only, so the samples never put a wrong value into another key of that section (dictation
//! would refuse the file, the program would not).

use dictate::config::Config as Dictation;
use dictate_palette::config::Config as Palette;

/// Both read `toml` alike: the same values, or both refuse it naming the same field.
fn same(toml: &str) {
    match (Dictation::from_toml(toml), Palette::from_toml(toml)) {
        (Ok(d), Ok(p)) => {
            let (x, y) = (&p.palette, &d.palette);
            assert_eq!((x.enabled, x.frecency, x.project_depth, x.timeout_ms), (y.enabled, y.frecency, y.project_depth, y.timeout_ms), "{toml}");
            assert_eq!((x.model.as_str(), x.web_search_url.as_str()), (y.model.as_str(), y.web_search_url.as_str()), "{toml}");
            assert_eq!(x.project_roots, y.project_roots, "{toml}");
            assert_eq!(x.root_paths(), y.root_paths(), "{toml}");
            for (a, b) in [
                (&x.terminal, &y.terminal),
                (&x.project_command, &y.project_command),
                (&x.clipboard_command, &y.clipboard_command),
                (&x.emoji_command, &y.emoji_command),
            ] {
                assert_eq!(a, b, "{toml}");
            }
            assert_eq!(p.diagnose.enabled, d.diagnose.enabled, "{toml}");
            assert_eq!(p.ai, d.ai, "{toml}");
            assert_eq!(x.model_for(&p.ai), y.model_for(&d.ai), "{toml}");
        }
        (Err(d), Err(p)) => {
            // the program names the field of a failed check exactly as dictation does ("palette.project_roots[1]: ...")
            let e = d.downcast_ref::<dictate::config::ConfigError>().unwrap_or_else(|| panic!("{toml}: dictation refused it with {d:#}"));
            let section = e.field.split(['.', '[']).next().unwrap_or_default();
            if e.msg.starts_with("invalid type") {
                // a value of the wrong type: dictation's message quotes the value, the program's names only the section
                assert!(p.starts_with(&format!("{section}: ")) && !p.contains("invalid type"), "{toml}: dictation {d:#}, program {p}");
            } else if e.msg.starts_with("unknown field") {
                // dictation has the key in the path (`palette.what`), the program names the section and the key
                let key = e.field.rsplit('.').next().unwrap_or_default();
                assert_eq!(p, format!("{section}: unknown field `{key}`"), "{toml}: dictation {d:#}");
            } else {
                assert!(p.starts_with(&format!("{}: ", e.field)), "{toml}: dictation {d:#}, program {p}");
            }
        }
        (d, p) => panic!("{toml}: dictation {:?}, program {:?}", d.map(|_| ()), p.map(|_| ())),
    }
}

#[test]
fn defaults_and_files_without_the_sections_read_the_same() {
    same("");
    same("threads = 8\n[overlay]\nmax_width = 800\n");
    same("[palette]\n");
    same("[diagnose]\n");
    // the palette's own defaults are those of dictation
    let (d, p) = (Dictation::default(), Palette::default());
    assert_eq!(p.palette.project_roots, d.palette.project_roots);
    assert_eq!(p.palette.web_search_url, d.palette.web_search_url);
    assert_eq!((p.palette.timeout_ms, p.palette.project_depth), (d.palette.timeout_ms, d.palette.project_depth));
    assert_eq!(p.diagnose.enabled, d.diagnose.enabled);
}

#[test]
fn the_full_file_reads_the_same() {
    // every key of dictation, as `get_config` gives it (the modes in their old full form)
    let full = toml::to_string(&Dictation::default().to_json()).unwrap();
    same(&full);
    let mut c = Dictation::default();
    c.palette.enabled = false;
    c.palette.project_roots = vec!["/srv/git".into(), "~/work".into()];
    c.palette.project_depth = 4;
    c.palette.frecency = false;
    c.palette.web_search_url = "https://example.org/find/{query}#top".into();
    c.palette.model = "m-pal".into();
    c.palette.timeout_ms = 20_000;
    c.palette.terminal = vec!["wezterm".into(), "start".into(), "--".into()];
    c.palette.project_command = vec!["/opt/tools/claude".into(), "--resume".into()];
    c.palette.clipboard_command = vec!["copyq".into(), "toggle".into()];
    c.palette.emoji_command = vec!["bemoji".into()];
    c.diagnose.enabled = true;
    c.ai.model = "m-ai".into();
    same(&toml::to_string(&c.to_json()).unwrap());
    // and as the settings window saves it (only what differs from the defaults)
    same(&c.render_toml("").unwrap());
}

#[test]
fn bounds_and_checks_read_the_same() {
    for t in [
        "[palette]\ntimeout_ms = 1000\n",
        "[palette]\ntimeout_ms = 999\n",
        "[palette]\ntimeout_ms = 60000\n",
        "[palette]\ntimeout_ms = 60001\n",
        "[palette]\ntimeout_ms = \"slow\"\n",
        "[palette]\nproject_depth = 1\n",
        "[palette]\nproject_depth = 4\n",
        "[palette]\nproject_depth = 0\n",
        "[palette]\nproject_depth = 5\n",
        "[palette]\nproject_roots = []\n",
        "[palette]\nproject_roots = [\"/a\", \"~\", \"~/b\"]\n",
        "[palette]\nproject_roots = [\"/a\", \"\"]\n",
        "[palette]\nproject_roots = [\"relative/dir\"]\n",
        "[palette]\nproject_roots = [\"~other\"]\n",
        "[palette]\nproject_roots = [\"/a\\nb\"]\n",
        "[palette]\nenabled = \"yes\"\n",
        "[palette]\nfrecency = 1\n",
        "[palette]\nwhat = 1\n",
        "[palette]\nmodel = \" m-pal \"\n",
        "[palette]\nmodel = \"m\\u0007\"\n",
        "[palette]\nmodel = 5\n",
        "[diagnose]\nenabled = true\n",
        "[diagnose]\nenabled = \"yes\"\n",
        "[ai]\nremoved_modes = [\"email\"]\n[ai.modes]\nmine = \"Do it.\"\n",
        "[ai]\ntimeout_ms = 5\n",
        "[ai]\nmodel = \"m-ai\"\n[palette]\nmodel = \"\"\n",
    ] {
        same(t);
    }
}

#[test]
fn the_search_address_is_checked_alike() {
    for url in [
        "https://duckduckgo.com/?q={query}",
        "https://example.org/search/{query}",
        "https://example.org/#{query}",
        "http://example.org/?q={query}",
        "https://example.org/",
        "https://example.org/{query}/{query}",
        "https://{query}.example.org/",
        "https://example.org:{query}/",
        "https://user:{query}@example.org/",
        "https://user:pw@example.org/?q={query}",
        "https:///?q={query}",
        "https://exa mple.org/?q={query}",
        "",
    ] {
        same(&format!("[palette]\nweb_search_url = {}\n", toml::Value::String(url.into())));
    }
}

#[test]
fn custom_commands_are_checked_alike() {
    let argv = |name: &str, value: &str| format!("[palette]\n{name} = {value}\n");
    for name in ["terminal", "project_command", "clipboard_command", "emoji_command"] {
        for v in [
            "[]",
            "[\"alacritty\", \"-e\"]",
            "[\"/opt/my term/bin/term\"]",
            "[\"/opt/my term/bin/term \"]",
            "[\"\"]",
            "[\"alacritty\", \"\"]",
            "[\"-e\"]",
            "[\"bin/term\"]",
            "[\" alacritty\"]",
            "[\"kitty -e\"]",
            "[\"alacritty\", \"-e\\n\"]",
            "[\"a\\u0000b\"]",
            "\"alacritty -e\"",
        ] {
            same(&argv(name, v));
        }
        // the bounds: 32 entries, 1024 bytes
        let entries = |n: usize| format!("[{}]", vec!["\"x\""; n].join(", "));
        same(&argv(name, &entries(32)));
        same(&argv(name, &entries(33)));
        same(&argv(name, &format!("[\"a\", \"{}\"]", "y".repeat(1024))));
        same(&argv(name, &format!("[\"a\", \"{}\"]", "y".repeat(1025))));
    }
    same(&format!("[palette]\nproject_roots = [{}]\n", vec!["\"/a\""; 32].join(", ")));
    same(&format!("[palette]\nproject_roots = [{}]\n", vec!["\"/a\""; 33].join(", ")));
}

/// The constants and fixed texts the program shares with dictation.
#[test]
fn the_constants_and_texts_are_those_of_dictation() {
    use dictate::config as d;
    use dictate_palette::config as p;
    assert_eq!(p::DEFAULT_ROOT, d::PALETTE_DEFAULT_ROOT);
    assert_eq!(p::DEFAULT_DEPTH, d::PALETTE_DEFAULT_DEPTH);
    assert_eq!(p::DEFAULT_SEARCH_URL, d::PALETTE_DEFAULT_SEARCH_URL);
    assert_eq!(p::QUERY_PLACEHOLDER, d::PALETTE_QUERY_PLACEHOLDER);
    assert_eq!(p::MAX_ROOTS, d::PALETTE_MAX_ROOTS);
    assert_eq!(p::DEPTH_RANGE, d::PALETTE_DEPTH_RANGE);
    assert_eq!(p::DEFAULT_TIMEOUT_MS, d::PALETTE_DEFAULT_TIMEOUT_MS);
    assert_eq!(p::TIMEOUT_RANGE, d::PALETTE_TIMEOUT_RANGE);
    assert_eq!(p::MAX_ARGV, d::PALETTE_MAX_ARGV);
    assert_eq!(p::MAX_ARG_BYTES, d::PALETTE_MAX_ARG_BYTES);
    assert_eq!(dictate_palette::DISABLED, dictate_actions::server::PALETTE_OFF);
}

/// Review of 10c-1, S2: the overlay and the palette panel name the default configuration file without `dictate-config`
/// (`dictate_socket::client::default_config_path`); it is the file that dictation and `dictate-palette` compute.
#[test]
fn the_default_configuration_file_is_the_same_for_every_client() {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty());
    let xdg = std::env::var_os("XDG_CONFIG_HOME");
    let named = dictate_socket::client::default_config_path(xdg, home.clone()).expect("a test run has HOME");
    assert_eq!(named, Dictation::default_path());
    assert_eq!(named, dictate_palette::default_config_path());
}
