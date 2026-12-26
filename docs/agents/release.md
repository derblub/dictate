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
- **Rezepte und Pakete** (Block 13b, `packaging/aur/`): `PKGBUILD` (`dictate`, CUDA), `dictate-cpu/` und `dictate-tools/` (ein Bau, vier
  Pakete `dictate-text`, `dictate-actions`, `dictate-palette`, `dictate-diagnose`, ohne CUDA und ONNX Runtime). Eine Datei gehört genau
  einem Paket; `ai.toml` gehört keinem. Ein neues Programm eines Werkzeugs kommt in `_crates` und in seine Funktion `package_…` von
  `dictate-tools`, bei neuem Namen auch in `_not_here` der beiden anderen Rezepte.
- **Bau-Test der Rezepte:** `scripts/aur-build.sh dictate|dictate-cpu|dictate-tools` im Container (Aufruf im Kopf des Skripts), aus dem
  committeten Stand, mit `--released` aus der Quelle, die das Rezept nennt. Prüft `.SRCINFO`, doppelte Dateien, fremde Units, Bibliotheken
  und die Installation. Die CI baut alle drei ohne `check()` (Job `packages`). Lokal unter dem Host-Lock mit
  `CMAKE_CUDA_ARCHITECTURES=86`.
- **Reihenfolge eines Release**, jeder Schritt nach außen mit Freigabe: (1) Version in `Cargo.toml`, `CHANGELOG.md`, `README.md` (dort steht, ab wann es
  die Pakete der Werkzeuge gibt). (2) Tag und GitHub-Release; `.github/workflows/release.yml` hängt danach `dictate-VERSION.tar.gz` und die
  Listen `dictate.sha256`, `dictate-cpu.sha256`, `dictate-tools.sha256` an (`scripts/release-source.sh`). Es müssen alle vier Dateien da sein
  (`gh release view vVERSION --json assets`). Bricht das Hochladen mittendrin ab, scheitert ein neuer Lauf an den Dateien, die schon da sind, denn der Workflow ersetzt
  nie eine: die vorhandenen mit `gh release delete-asset vVERSION NAME` löschen, dann `gh run rerun ID --failed`. Das geht nur, solange kein Rezept mit dieser
  Prüfsumme veröffentlicht ist. (3) In allen drei Rezepten `pkgver`,
  `pkgrel=1`, die Quelle auf den Anhang `$url/releases/download/v$pkgver/dictate-$pkgver.tar.gz` umstellen (für 0.4.0 gibt es ihn nicht, darum steht dort noch
  das Archiv des Tags) und die Prüfsumme eintragen. Die Summe kommt aus dem eigenen Klon, nicht nur aus der Liste am Release:
  `git fetch --tags`, `scripts/release-source.sh ORDNER vVERSION vVERSION`, dann mit dem heruntergeladenen Anhang vergleichen (`cmp`; bei anderer
  gzip-Version beide mit `gzip -dc` entpacken und die tar-Dateien vergleichen, eingetragen wird dann die Summe des Anhangs). Bei einem Unterschied anhalten.
  Danach `.SRCINFO`. (4) Bau-Test mit `--released`. (5) Upload:
  zuerst `dictate-tools` (neues AUR-Repo), dann `dictate` und `dictate-cpu`, damit der Hinweis beim Update auf Pakete zeigt, die es gibt.
- **Actions im Release-Workflow** stehen auf einem festen Commit mit der Version als Kommentar (der Job darf schreiben); Dependabot hebt beides zusammen an.
