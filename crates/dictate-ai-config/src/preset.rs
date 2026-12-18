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

//! Provider presets (`AiPreset`, `AI_PRESETS`) and the checked endpoint URL (`Endpoint`, `parse_endpoint`).

/// Vorauswahl eines KI-Anbieters: bestimmt Protokoll und Standard-Basis-URL. Daemon und GUI nutzen dieselbe Tabelle.
pub struct AiPreset {
    pub id: &'static str,
    /// Anzeigename im GUI
    pub name: &'static str,
    /// `ollama` | `openai` | `anthropic`
    pub protocol: &'static str,
    /// Basis-URL inklusive Version; leer = frei (Custom)
    pub base: &'static str,
    /// Der Text verlässt den Rechner
    pub cloud: bool,
    /// Modell bei leerem `ai.model`; leer = keins: der Katalog hängt vom Server ab (lokale Server, Vermittler) oder
    /// ist hier nicht geprüft, dann muss der User ein Modell eintragen
    pub default_model: &'static str,
}

/// Vorgabemodell für Claude: schnell und günstig genug fürs Diktat (Denk-Parameter in `dictate_ai::client`, `Thinking`).
pub const ANTHROPIC_DEFAULT_MODEL: &str = "claude-haiku-5-5";
/// Vorgabemodell für Ollama (Empfehlung im README).
pub const OLLAMA_DEFAULT_MODEL: &str = "qwen2.5:7b-instruct";

pub const AI_PRESETS: &[AiPreset] = &[
    AiPreset {
        id: "anthropic",
        name: "Anthropic (Claude)",
        protocol: "anthropic",
        base: "https://api.anthropic.com",
        cloud: true,
        default_model: ANTHROPIC_DEFAULT_MODEL,
    },
    AiPreset { id: "openai", name: "OpenAI", protocol: "openai", base: "https://api.openai.com/v1", cloud: true, default_model: "" },
    AiPreset {
        id: "google",
        name: "Google Gemini",
        protocol: "openai",
        base: "https://generativelanguage.googleapis.com/v1beta/openai",
        cloud: true,
        default_model: "",
    },
    AiPreset { id: "mistral", name: "Mistral", protocol: "openai", base: "https://api.mistral.ai/v1", cloud: true, default_model: "" },
    AiPreset { id: "xai", name: "xAI (Grok)", protocol: "openai", base: "https://api.x.ai/v1", cloud: true, default_model: "" },
    AiPreset { id: "deepseek", name: "DeepSeek", protocol: "openai", base: "https://api.deepseek.com/v1", cloud: true, default_model: "" },
    AiPreset { id: "groq", name: "Groq", protocol: "openai", base: "https://api.groq.com/openai/v1", cloud: true, default_model: "" },
    AiPreset { id: "openrouter", name: "OpenRouter", protocol: "openai", base: "https://openrouter.ai/api/v1", cloud: true, default_model: "" },
    AiPreset { id: "ollama", name: "Ollama (local)", protocol: "ollama", base: "http://127.0.0.1:11434", cloud: false, default_model: OLLAMA_DEFAULT_MODEL },
    AiPreset { id: "lmstudio", name: "LM Studio (local)", protocol: "openai", base: "http://127.0.0.1:1234/v1", cloud: false, default_model: "" },
    AiPreset { id: "custom", name: "Custom", protocol: "openai", base: "", cloud: true, default_model: "" },
];

pub fn ai_preset(id: &str) -> Option<&'static AiPreset> {
    AI_PRESETS.iter().find(|p| p.id == id)
}

/// Alter Vorgabewert von `ai.endpoint` (vor Schema 2.1). Er stand in vielen Configs und galt bei den anderen
/// Protokollen als „nicht gesetzt“ – das leitete Text unbemerkt zur Cloud um. Heute ist der Vorgabewert leer.
pub(crate) const OLLAMA_DEFAULT_ENDPOINT: &str = "http://127.0.0.1:11434";

/// Eine geprüfte Endpoint-URL (http/https, mit Host).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub https: bool,
    /// Host ohne Klammern, klein geschrieben
    pub host: String,
    /// Zugangsdaten in der URL (`user:pw@`), nie erlaubt
    pub has_userinfo: bool,
    /// Loopback: `127.0.0.0/8`, `::1` (auch als IPv4-gemappt) oder `localhost`
    pub local: bool,
}

/// Zerlegt eine URL mit dem `url`-Crate (dasselbe, das der HTTP-Client `dictate-net` benutzt, also keine abweichende
/// Lesart des Hosts).
pub fn parse_endpoint(s: &str) -> Result<Endpoint, String> {
    use url::{Host, Url};
    let u = Url::parse(s.trim()).map_err(|_| "is not a valid URL".to_string())?;
    let https = match u.scheme() {
        "http" => false,
        "https" => true,
        _ => return Err("must start with http:// or https://".into()),
    };
    let (host, local) = match u.host() {
        None => return Err("has no host".into()),
        Some(Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            let local = d == "localhost";
            (d, local)
        }
        Some(Host::Ipv4(a)) => (a.to_string(), a.is_loopback()),
        Some(Host::Ipv6(a)) => (a.to_string(), a.is_loopback() || a.to_ipv4_mapped().is_some_and(|v| v.is_loopback())),
    };
    Ok(Endpoint { https, host, has_userinfo: !u.username().is_empty() || u.password().is_some(), local })
}
