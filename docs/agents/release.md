# Lizenzen, öffentliches Repo und Release

Aus der früheren `CLAUDE.md` (Fallen), unverändert verschoben.

## Fallen

- **Lizenzköpfe** (seit U1, `PLAN-lizenz.md`): jede neue `.rs`-Datei beginnt mit dem Kopf aus `RS_HEADER` in
  `tests/license_headers.rs` (byte-genau, dann Leerzeile), jedes neue Shell- oder Python-Skript trägt nach dem Shebang
  den Kurzkopf `SCRIPT_HEADER`; der Test im Schritt `unit` findet fehlende. Ausgenommen sind nur fremde Dateien in
  `THIRD_PARTY` (dort: der Gradle-Wrapper `android/testrecorder/gradlew`, Apache-2.0) und Gradle-Ausgaben unter
  `android/**/build/`; Kotlin- und Gradle-Dateien (`.kt`, `.kts`) unter `android/` tragen den Kurzkopf mit `//`
  (`KOTLIN_HEADER`, ebenfalls geprüft).
- **Drittlizenzen** (seit U2, `PLAN-lizenz.md`): `THIRD-PARTY-LICENSES.txt` und `licenses/rust-std-*.html` sind
  erzeugt, nie von Hand ändern; nach jeder Änderung an `Cargo.lock`, Features oder `rust-toolchain.toml`
  `scripts/third-party-licenses.py` laufen lassen und das Ergebnis mitcommitten (Schritt `licenses` prüft es und mit
  `cargo deny` die Erlaubnisliste `deny.toml`). Ein neues Paket ohne Lizenzdatei bricht das Skript ab: Datei aus dem
  Upstream am Commit aus `.cargo_vcs_info.json` nach `licenses/upstream/` legen, `UPSTREAM` und `SOURCES.md`
  ergänzen. Eine neue Lizenz in `deny.toml` nur mit Beleg der GPL-Kompatibilität (Abschnitt 2 des Plans).
  `default_fonts` von egui/eframe bleibt aus (Daniel, 23.11.: keine fremde Schrift im GPL-Binary; `deny.toml` lässt
  OFL und Ubuntu Font Licence absichtlich nicht zu); Schriften nur vom System (`gui::fonts`). Das gilt auch für den
  Dependabot-PR (cargo, monatlich): auf seinem Branch neu erzeugen und mitcommitten.
- **Das Repo ist öffentlich** (seit 24.11.2026, U5): Alles darin, auch die Pläne und diese Datei, steht im Netz. Keine
  Geheimnisse, fremden Namen, Kennungen oder geschäftlichen Angaben (Preise, Zahlungsanbieter, Steuern) hineinschreiben;
  Geschäftliches gehört in die private Datei außerhalb des Repos. `README.md` ist nur englisch (Daniel, F4). Vor einem
  Push, der nach außen wirkt, wird der Baum mit `git archive` exportiert und mit gitleaks und dem Prüfskript der U5a
  gelesen (das Skript enthält Suchmuster für Geschäftliches und liegt darum privat gesichert, nicht im Repo; es
  gibt nie einen gefundenen Wert aus). Secret Scanning mit Push Protection und Private Reporting sind auf GitHub an.
  Die unversionierten Ordner `reports/` und `research_notes/` im Archiv-Checkout (`/home/git/blub/dictate-archiv`)
  sind Daniels private Recherche: nicht anfassen, nie committen.
- **Release und AUR** (U5 Schritt 6, `packaging/aur/`): Eine neue Fassung ist ein neuer Tag; Tag, GitHub-Release und
  AUR-Upload nur mit Daniels Freigabe je Schritt. Danach `updpkgsums`, `.SRCINFO` nur aus `makepkg --printsrcinfo`, im
  Arbeitsklon außerhalb des Repos (`/home/git/blub/aur-dictate`, AUR-Konto `derblub`) committen und pushen. Der
  Bau-Test des PKGBUILD im Container `archlinux:latest` (Skript privat gesichert) belegt mit allen
  Standardarchitekturen den Host über eine Stunde: Wiederholungen mit `CMAKE_CUDA_ARCHITECTURES=86` und unter dem
  gemeinsamen Host-Lock (Datei in `~/.cache`, Vorgabe der Sitzungen).
