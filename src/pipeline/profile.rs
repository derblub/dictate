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

//! Profile selection and the profile rules live in `dictate-finish` (phase 1, block 5); this module reads them from the
//! configuration.

use crate::config::{Config, ProfileCfg};
pub use dictate_finish::profile::{apply, set_first_case, strip_punctuation};

/// Profil für diese Sitzung; `None`, wenn das Feature aus ist oder kein Profil passt (auch kein `default`).
pub fn active<'a>(cfg: &'a Config, app: Option<&str>) -> Option<&'a ProfileCfg> {
    dictate_finish::profile::active(&cfg.profiles, cfg.features.profiles, app)
}

/// Sprache für diese Sitzung, wenn das Profil eine eigene festlegt.
pub fn language(cfg: &Config, app: Option<&str>) -> Option<String> {
    active(cfg, app).map(|p| p.language.trim()).filter(|l| !l.is_empty()).map(str::to_string)
}

/// Custom speech model for this session if the active profile sets one: `(profile_name, raw_model)`.
pub fn model<'a>(cfg: &'a Config, app: Option<&str>) -> Option<(&'a str, &'a str)> {
    active(cfg, app).map(|p| (p.name.as_str(), p.model.trim())).filter(|(_, m)| !m.is_empty())
}

/// Leerzeichen nach dem Diktat: das Profil hat Vorrang vor `typing.trailing_space`.
pub fn trailing_space(cfg: &Config, profile: Option<&ProfileCfg>) -> bool {
    dictate_finish::profile::trailing_space(cfg.typing.trailing_space, profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal() -> ProfileCfg {
        ProfileCfg {
            name: "terminal".into(),
            match_class: vec!["Alacritty".into(), "kitty".into()],
            punctuation: "strip".into(),
            capitalize_first: false,
            trailing_space: false,
            ..ProfileCfg::default()
        }
    }

    #[test]
    fn selection_respects_feature_and_default() {
        let mut c = Config::default();
        let mut d = ProfileCfg { name: "default".into(), language: "en".into(), trailing_space: false, ..ProfileCfg::default() };
        c.profiles = vec![terminal(), d.clone()];
        assert_eq!(active(&c, Some("ALACRITTY")).unwrap().name, "terminal");
        assert_eq!(active(&c, Some("firefox")).unwrap().name, "default");
        assert_eq!(active(&c, None).unwrap().name, "default");
        assert_eq!(language(&c, Some("firefox")).as_deref(), Some("en"));
        assert_eq!(language(&c, Some("kitty")), None);
        assert!(!trailing_space(&c, active(&c, Some("kitty"))));
        c.features.profiles = false;
        assert!(active(&c, Some("kitty")).is_none());
        assert!(trailing_space(&c, None));
        d.name = "other".into();
        c.features.profiles = true;
        c.profiles = vec![d];
        assert!(active(&c, Some("firefox")).is_none());
    }

    #[test]
    fn model_override_follows_profile_selection() {
        let mut c = Config::default();
        let mut term = terminal();
        term.model = "~/models/parakeet".into();
        let def = ProfileCfg { name: "default".into(), ..ProfileCfg::default() };
        c.profiles = vec![term, def];

        assert_eq!(model(&c, Some("Alacritty")), Some(("terminal", "~/models/parakeet")));
        assert_eq!(model(&c, Some("firefox")), None);
        assert_eq!(model(&c, None), None);

        c.features.profiles = false;
        assert_eq!(model(&c, Some("Alacritty")), None);
    }
}
