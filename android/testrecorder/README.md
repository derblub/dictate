# Test recorder

A small Android development tool: it records the test sentences for dictate on a phone or tablet and sends each
recording to a receiver on the development machine, reached through Tailscale. It records the way a dictation app
would (`AudioRecord`, source `VOICE_RECOGNITION`, 16 kHz mono 16-bit PCM). The interface is German because the test
sentences are German.

Recordings are private: they go only to the receiver in your own tailnet, never to any other service. The app has no
analytics, no Google services and only two permissions (`RECORD_AUDIO`, `INTERNET`); backup and device transfer are
off. A take is written to the app's private storage, uploaded right after you stop, and the file is deleted as soon as
the receiver confirms it ("Anhören" plays the take from memory). Unsent takes are dropped when you leave the sentence
or restart the app.

## Receiver

`tests/speech/recorder_server.py` (Python standard library only) serves the sentences of a kit folder and stores the
uploads. The kit folder holds `saetze.tsv` (tab-separated, columns `id`, `sprechtext`, `solltext`); the receiver sends
only `id` and `sprechtext` to the phone. Recordings land in `<kit>/aufnahmen/<id>.wav` (files 0600, folder 0700); a new
recording of the same sentence replaces the old one.

```bash
tests/speech/recorder_server.py start /path/to/kit --login <login> --peer <phone>   # user unit, then the serve command
tests/speech/recorder_server.py check                # unit running, :8447 published to its socket?
tests/speech/recorder_server.py stop                 # stop the unit, then the command that removes :8447
tests/speech/recorder_server.py serve /path/to/kit --login <login> --peer <phone> \
  --socket /run/user/<uid>/dictate-recorder/r.sock
```

The script never changes the `tailscale serve` config and never calls `sudo`. Changing that config needs root here (a
config with a path handler or a Unix-socket backend), so you run the one command for `:8447` yourself:

- `start` starts the receiver as the transient user unit `dictate-recorder` and prints
  `sudo tailscale serve --bg --yes --https=8447 unix:<socket>`. It then reads the config as the user
  (`tailscale serve status --json`, no root needed) for up to ten minutes (`--wait`) until `:8447` is there, and checks
  that it points to the receiver's socket and that every other entry is unchanged.
- `stop` stops the unit, prints `sudo tailscale serve --yes --https=8447 off` and waits until the entry is gone, again
  checking that nothing else changed.
- `check` says whether the unit runs and `:8447` points to its socket.

The script prints only facts about `:8447`, never the other entries. If the config cannot be read as the user, it says
so and asks you to look at `sudo tailscale serve status` yourself.

`--login` is the login of the phone's user and `--peer` the phone, by its Tailscale IP or device name, both as
`tailscale status` shows them. They are arguments, never stored in the repository. The receiver reads the phone's
addresses once at start (`tailscale status --json`, no root), all of them, so the phone may connect over IPv4 or IPv6.

The receiver listens on a Unix socket in a private directory (default
`$XDG_RUNTIME_DIR/dictate-recorder/recorder.sock`, directory 0700, socket 0600), not on a TCP port, and
`tailscale serve` proxies `:8447` to that socket. A request must carry what serve sends for a request from the phone:

- `Host: localhost`, which serve sends to a Unix-socket backend;
- `X-Forwarded-For` with exactly one of the phone's addresses. Serve sets it to the Tailscale address the connection
  came from, whatever the sender put there;
- `Tailscale-User-Login` equal to `--login`. Serve removes that header from incoming requests and sets it from the
  tailnet identity of the sending device (untagged devices only).

What this protects: serve also listens on the development machine's own Tailscale addresses, for local programs.
Such a connection, from any user on the machine, arrives from one of those addresses and carries the login of the
machine's owner, which is often the phone's user too. The source check refuses it, and requests from the machine's own
addresses (`tailscale ip`) are always refused. Other devices of the same user are refused as well. What it does not
protect against: root, and programs of the user who runs the receiver, which can connect to the socket directly and
set these headers themselves (they can read the kit folder anyway). Other users cannot reach the socket itself.

The receiver accepts only ids from the table and only `audio/wav` uploads of at most 15 MB (four at a time, each within
30 seconds) that parse as 16 kHz mono 16-bit PCM; it serves no files. Its log holds method, route, id, status and the
type of an unexpected error, never text, audio, the login, the phone, header values or the kit path. journald stores
a unit's command line and description with each of its lines, so `start` puts neither kit path, login nor phone
there: it hands them to the unit in a 0600 file next to the socket, which the unit reads and removes, and gives the
unit a fixed description. An error that stops the receiver prints only its type.

Unit tests: `scripts/check.sh --only recorder`.

## Build

Needs the Android SDK (platform 37, build tools 37.0.0) and a JDK 17 or newer. From this folder:

```bash
ANDROID_HOME=/opt/android-sdk ./gradlew --no-daemon \
  -Ptestrecorder.receiverUrl=https://<host>.<tailnet>.ts.net:8447 \
  testDebugUnitTest lintDebug assembleDebug
```

The APK is `app/build/outputs/apk/debug/app-debug.apk` (debug-signed). `testrecorder.receiverUrl` is the address the
app starts with; it is not in the repository because it names a private machine. Without it the app asks for the
address on the first start. Only `https` addresses are accepted. On a shared machine run the build under the host's
build lock (`flock <lock> nice -n 10 ./gradlew …`).

The unit tests cover the WAV writer (header, sizes, sample order) and the upload client against a local test server.

Gradle checks every dependency and plugin against the SHA-256 sums in `gradle/verification-metadata.xml`. After
changing a version, regenerate the file with the same tasks plus `--write-verification-metadata sha256` and review
its diff before committing it. The file was generated on Linux; a build on macOS or Windows needs that system's
platform artifacts (such as `aapt2`) added the same way.

A debug build is debuggable: while a take is not sent yet, someone with USB debugging on the unlocked phone could
copy it out of the app's storage (`adb run-as`). Takes are deleted once the receiver confirmed them.

## Install and use

Copy the APK to the phone (for example through a Tailscale-served folder), open it and allow installing from that
source. Turn Tailscale on, start the receiver, open "Testdiktate":

- "Satz 3 von 18" and the sentence to speak; speak as you usually dictate and say the commands ("Komma", "Punkt",
  "Fragezeichen", "Neuer Absatz").
- "Aufnahme starten" / "Aufnahme stoppen" with timer and level meter. After stopping the take is sent at once.
- Then "Anhören", "Nochmal" (record again, replaces the upload), "Weiter"; "Zurück" and "Überspringen" below. The
  numbered tiles show which sentences the receiver already has; tap one to jump there.
- If sending fails (Tailscale off, receiver stopped, an answer that is not the receiver's confirmation) the take stays
  on the phone and "Erneut senden" retries. It stays only until you leave the sentence ("Weiter", "Zurück",
  "Überspringen", a tile) or close or restart the app: then the unsent take is dropped without asking. A completely
  silent take (another app holds the microphone) is not sent.
- "Einstellungen" changes the receiver address.

A recording stops by itself after five minutes and when the app goes to the background.
