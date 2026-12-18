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
tests/speech/recorder_server.py start /path/to/kit   # user unit dictate-recorder + `tailscale serve` on :8447
tests/speech/recorder_server.py stop                 # removes exactly that serve entry and the unit
tests/speech/recorder_server.py serve /path/to/kit --port 8099   # foreground, for trying it out
```

The receiver binds to `127.0.0.1` only and refuses every request without the `Tailscale-User-Login` header that
`tailscale serve` adds. It accepts only ids from the table and only `audio/wav` uploads of at most 15 MB that parse as
16 kHz mono 16-bit PCM; it serves no files. Its log holds method, route, id and status, never text, audio or header
values. `start` and `stop` print `tailscale serve status` before and after and change only the `:8447` entry; they
call `sudo -n tailscale serve` because a serve config with a path handler can only be changed by root.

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

## Install and use

Copy the APK to the phone (for example through a Tailscale-served folder), open it and allow installing from that
source. Turn Tailscale on, start the receiver, open "Testdiktate":

- "Satz 3 von 18" and the sentence to speak; speak as you usually dictate and say the commands ("Komma", "Punkt",
  "Fragezeichen", "Neuer Absatz").
- "Aufnahme starten" / "Aufnahme stoppen" with timer and level meter. After stopping the take is sent at once.
- Then "Anhören", "Nochmal" (record again, replaces the upload), "Weiter"; "Zurück" and "Überspringen" below. The
  numbered tiles show which sentences the receiver already has; tap one to jump there.
- If sending fails (Tailscale off, receiver stopped) the take stays on the phone and "Erneut senden" retries.
- "Einstellungen" changes the receiver address.

A recording stops by itself after five minutes and when the app goes to the background.
