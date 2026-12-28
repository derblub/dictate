# Configuration files

Which program reads and writes which configuration file (phase 1, block 12, decisions D5 and D6). The rules live in the
crate `dictate-config-files`; every program asks it for its settings and checks only its own sections.

## Files

All files stand in one folder, `~/.config/dictate/` unless a program is started with `--config FILE`.

| File | Holds | Written by |
|---|---|---|
| `config.toml` | all sections (the only file up to 0.4.0) | dictation, as long as `dictate.toml` does not exist |
| `dictate.toml` | the settings of dictation, and `typing.terminal_classes` | dictation (`set_config`, or the settings window without a daemon) |
| `ai.toml` | the keys of `[ai]` at the top level: provider, endpoint, `api_key_file`, default model, modes, limits | the settings windows of the tools: `dictate-text settings`, `dictate-actions settings`, `dictate-palette settings`, `dictate-diagnose settings` |
| `text.toml` | only `[ai] model` | the settings window of `dictate-text` |
| `actions.toml`, `palette.toml`, `diagnose.toml` | the keys of `[actions]`, `[palette]`, `[diagnose]` at the top level, and `[ai] model` | the settings window of the tool: `dictate-actions settings`, `dictate-palette settings`, `dictate-diagnose settings` |

- **One rule for every reader:** a key comes from its new file if that file exists, otherwise from its section in
  `config.toml`. Without new files everything is as before. No program creates the new files on its own; the user splits the old file
  with a command or a button ([below](#splitting-the-old-file)).
- **A lost `ai.toml` is no way back:** if a program has written `ai.toml` and the file is gone, no program reads the section
  `[ai]` of `config.toml`, which may name another provider. Every call to a provider then fails with a message that names the
  missing file; what needs no AI goes on. The next save of AI settings starts from the defaults. The mark is the lock
  file `ai.toml.lock`, which is not empty any more once the file was written: whoever wants the old section back deletes both
  files. Anything in its place that is no regular file, such as a link of a dotfile manager, counts as the mark. An `ai.toml` made by hand counts from the first save by a program on.
- **A lost file of a tool stops the tool:** the same mark holds for `actions.toml`, `palette.toml` and `diagnose.toml`. If a program
  has written the file and it is gone, its section in `config.toml` does not count any more, because its safeguards (`secrets`,
  `pseudonymize` and others) may be weaker than what the user has saved since. The tool refuses every request with a message that
  names the missing file and the ways out: put it back, save again in the settings window of the tool, or delete the lock file as
  well to use the old section. For the last one it says that the old values then apply again, also a `pseudonymize` that is off there. For the other programs the tool is off then: dictation offers no text actions, and `dictate-actions` answers
  nothing for the palette. The list `terminal_classes` stays, it belongs to dictation. Where no program has ever written the file, nothing changes.
- **A lost `dictate.toml` stops dictation at its start:** the same mark holds for it. `config.toml` may still have the history switched on
  that the user has switched off since, so dictation does not start with it. The message names the missing file and the two ways out: put it back, or delete
  `dictate.toml.lock` as well to use `config.toml` with its old values. The service tries again every two seconds, so it starts by itself once the file is back.
  A running dictation keeps its settings and refuses to read or save (below). `dictate-actions` stops as well, because the list of terminals, in which it never
  replaces a selection, stands in this file. A `dictate.toml` made by hand counts from the first save by dictation on.
- A first write that is interrupted before the file is there leaves a different note in the lock file. The programs treat the file as lost, and the message says that
  its writing was interrupted; the old section still holds every setting, so nothing is gone.
- If the separate `ai.toml` cannot be read or fails validation, dictation ignores that entire file and sets `ai_off`.
  It keeps the local text even for profiles that name a mode. A successful reload after repair clears the notice.
  The tools still validate their input and migration still validates the complete configuration. An invalid legacy
  file or a bad dictation field still stops the load.
- Dictation loses its default mode with `ai.toml`, so without a notice it would only stop correcting. With AI switched on it says
  why AI is off when it reads the files (in its log, after a `reload` also as an `error` event) and once with the first
  dictation, whose text comes as dictated. `get_config` and `reload` answer with the reason in `ai_off`, which is
  not there otherwise. The settings window shows it on the page AI, and on every page while a correction or the text actions are on.
- Every new file starts with `schema_version = 2`; a file without it or with another number is refused.
- A few keys moved to another name: `actions.model`, `palette.model` and `diagnose.model` are `[ai] model` in the file of
  the tool; `features.actions` is `enabled` in `actions.toml`; `actions.terminal_classes` is `typing.terminal_classes` in
  `dictate.toml`. A key in the wrong file is refused with its name.
- `[ai]` in the file of a tool may hold `model` and nothing else.
- The new files belong to a file named exactly `config.toml`. `--config FILE` with any other name means this one file with
  all sections. The field `config` of the requests names `config.toml` as the name of the set, also if that file is gone.
- An API key never stands in one of these files, only the path of its file (`api_key_file`).
- A message about one of these files, also about `config.toml`, names the file and the place, with every program in the same
  words: the line where the file is no TOML, the field where a value is wrong, the section and the line of an unknown
  setting, with the setting that was probably meant (``palette: unknown setting (line 5), did you mean `model`?``). In the
  answer to `set_config`, `field` is then the section (empty at the top level) and there is no line.
- Messages about an error and logs never repeat a text from these files: a key pasted in the wrong place does not end up
  there. The log therefore does not name the AI model, an own mode or a project folder, and no message names the path in
  `api_key_file`. Exceptions: a mode with an ordinary short name is named in a message, and the log of dictation names the
  speech model and the microphone, which are chosen from a list. The settings window (`ai_test`, `ai_models`)
  shows the error text of the server without the key and the model that went to it, and without anything else that looks like
  a key.

## Splitting the old file

`dictate config migrate` splits `config.toml` into `ai.toml`, `actions.toml`, `palette.toml`, `diagnose.toml` and `dictate.toml`. Only the user starts it: with
`--apply`, or with the button on the page General of the settings window. Who never does keeps one file, and everything works as before.

| Call | What it does |
|---|---|
| `dictate config migrate`, `--preview` | prints what would be written, and writes nothing |
| `--apply` | writes the files that are missing, a copy `config.toml.bak-<time>` and `config.toml.migration`, the list of what it has written |
| `--rollback` | removes what the last `--apply` has written, if none of it has changed, so that `config.toml` holds again |

- `config.toml` is never changed. Afterwards no program reads it any more, except where a later file is missing that no program has written.
- What is written is what the preview shows, but for the path of the key file, which the preview does not name. If `config.toml` or one of the
  new files changes between the look and the button, nothing is written.
- A new file that is there already stays as it is and counts. A file that a program had written and that is lost stops the split with the message of the
  program: the old section holds what the user has replaced since. `text.toml` is not created, `config.toml` has nothing for it.
- Every new file holds exactly the settings of its section, and before anything is written the result is read again and compared with `config.toml` as a whole, the switches
  that protect the user included. The files of the tools come first and `dictate.toml` last, so at every point in between all settings
  hold. After an interruption (power, a full disk, a folder that cannot be written) the same call writes the rest.
  Interrupted in the moment between the note in the lock file and the new file, the program of that file stops and says so until then.
- **API keys:** a model that is a key is left out, so the default model applies; the command says where it stands (section and line) and never shows it. An address with `?` or `#`,
  a key in the place of its file or in any other setting stops the split, because only the user can say what should stand there instead; an address of a
  provider never steps in by itself. The copy of `config.toml` still holds what stood there.
- What only may be a secret is taken over, because the setting would not work without it: a model with a long word of letters and digits, and a
  `palette.web_search_url` with such a part or with a parameter like `token`. The command names the setting and its line, and the preview does not show the value.
- A setting or section that this version does not know stops the split, wherever it stands. It may be a misspelled protection, such as
  `secret = "block"` instead of `secrets` or `enabld = false`: before the split no program starts with it, after it all would, without the
  protection. The message names its section and line, neither the name nor the value, because it may hold anything, a password included. In a section
  whose program has its own file already it does not matter.
- A save by dictation or the settings window during the split waits and then goes to `dictate.toml`. The lock is on the folder, so it leaves no file. Editors and
  dictate 0.4.0 or older do not know it: if they change `config.toml` before a new file is written, the split stops and says so; a change in the instant
  between that comparison and the last file stays in `config.toml` only.
- Comments stay in `config.toml`. If `config.toml` is a link (stow, home-manager), it is read through the link; the new files are ordinary files, because a
  new file that is a link is read but not written.
- The way back needs `config.toml` and removes nothing if one of the files has changed, because the changes are only there. The message says how to go back
  without them. The lock files stay, emptied, so that no file counts as lost. A running dictation has to be restarted then.
- **Back to dictate 0.4.0 or older:** these versions read only `config.toml`, which is as it was before the split. Changes made since are not in it. Run `--rollback` before (or remove
  the new files and their `.lock` files), otherwise the new files hold again as soon as a later version is installed.
- A dictation that has been running since before the update to this version does not know the new files and goes on writing `config.toml`: restart it before the split.

## Writing

- A writer takes the lock `<file>.lock` next to the file (it stays there, with a short note from the first write on), reads the file again under the lock,
  changes only its own keys, checks the result as the readers do and replaces the file in one step (mode 0600). Two windows
  at once lose nothing of each other. A lock held for more than five seconds is an error, and nothing is written.
- A file that is a symbolic link is not written.
- A tool window compares the exact file contents under the write locks before it writes either page. A file that has
  changed since the last read, even just a comment, stops Apply. This includes a file that disappeared, was emptied
  or can no longer be read. The window reads again and keeps pending edits. What the user has not touched follows the file.
  If both changed the same setting, nothing is written and the window asks which one holds. Provider, endpoint, key file and
  model are one setting there, so a key file never ends up next to the address of another provider.
- Without a running service, `dictate-settings` starts the copy of `dictate` next to it to read and save under the same locks
  as dictation. The window sends the original and the edited values together. The writer reads the current file under the
  lock before merging (below). So a window that found no file, or one half written, does not replace a list of the whole one.
  A private socket pair carries those values, the server summary and migration previews. Nothing listens on a new address.
  Only the process that prepared a preview can apply it. Closing the preview discards the plan.
  A worker handles file requests and a separate thread supervises each helper. The 12-second deadline covers sending
  and receiving together. An idle preview stays open until the user decides. Linux terminates the helper if the
  window exits, even when the helper is stopped. If the split reply is lost, a fresh helper checks the files
  against the migration manifest and the digest of the original plan under the migration lock. The window reloads
  the settings, keeps pending edits and reports success only for an exact match. It never repeats the write.
  The window passes tool
  sections back as JSON for older services and links no typed tool configuration.
- If `ai.toml` or the file of the tool is lost, an open window says so and keeps what it shows. Saving then writes all of it to a new file. A loss that
  the window has not shown yet stops the save, because somebody may have deleted the file on purpose. The window that has read
  the file knows this also without the mark (a file made by hand); the programs then use the old section, and the window says that.
  A window that opens after the loss shows the defaults and says that as well.
- A list such as `ping_targets` counts as one setting: if both sides changed it, the window asks about the whole list.
- A window writes a mode only where it differs from the built-in ones, keeps comments, and refuses an `api_key_file` that is
  no path (it may be the key), also one that comes from the old file. While it is typed, everything but a path and its beginning
  is shown as dots, and a refused save takes it out of the field. A key next to a
  path (pasted without selecting the path first) counts as a key if it begins like the keys of Anthropic, OpenAI, OpenRouter,
  DeepSeek, Google, Groq, xAI or Hugging Face and has a long random part. A file whose name is made like that has to be renamed.
- An `endpoint` with `?` or `#` is refused when it is saved and when it is used: what stands behind it can be a key, and it would come
  before the path of the request. A file that has one still loads, so dictation without AI goes on. It stops only a change of the
  address itself, and in the settings windows of the tools one of the server, never another setting. These windows show the
  address without that part.
- Such an address never gets into a new `ai.toml`: while the old section has it, the window says so without showing that part, and
  writes no `ai.toml` until the user has entered an address or chosen another provider. It never falls back to the address of a
  provider by itself. Until then the old address stays in effect and every request to it is refused. The settings of the tool itself can be saved
  all the same. An address with a user name or password (`https://user:password@…`) is refused when the file is read, by the
  programs and by the window.
- A model that begins like such a key is refused when it is saved and when it is used, so it is no longer sent to the provider. The
  field "Model" says so at once, but the key stays readable there. A file that has one still loads, and it stops only a change of
  the model itself (in `dictate-text settings` one of the server). Whoever has saved a key there makes a new one.
- A new file never starts with such a key: if one stands in the place of a model in the old section (`[ai] model`, a model of a
  mode, or the model of the tool), the window leaves it out, says so without showing it, and Apply writes the new file without
  it. `config.toml` stays as it is, so the key has to be taken out there by hand.
- What cannot be told from a right entry: a key without a known beginning (Mistral, an own server) behind `/` or `~/` or in the
  field "Model", the first or last characters of a key alone, as while it is typed behind a path or deleted, and a key of small
  letters and digits behind a folder or file named `ta`, `ma`, `de`, `di` or `ri`, which looks like `disk-…` or `task-…`.
- With these exceptions the field of the key file gives a key to neither the clipboard nor PRIMARY, and undo does not bring it
  back. A path can be copied.
- After every save the window sends `reload` to dictation, which only then reads the mode names and limits and sees that a tool has a
  file of its own: a wrong model in the old section of that tool then no longer stops a save in `dictate-settings`. The window opens a
  configuration file with another name than `config.toml` for reading only.
- `config.toml` is written by dictation only, as before and without this lock. A section whose settings stand in a new file
  stays there as it is.
- Dictation does not depend on what the window of a tool saves in `ai.toml`: a profile may name a mode that is gone (the text
  stays as dictated), and a model of a tool that the server does not offer blocks only a change of the AI settings.
- `dictate-settings` changes no AI setting: its page AI has the switch `features.ai`, shows server, model and default mode, and
  opens `dictate-text settings`. When it gets the focus again it takes over what has changed meanwhile (from dictation, or from the
  files without one). A section with changes that are not saved yet stays as it is, also with rows that are only half filled in;
  the save keeps what has changed elsewhere in it. A file that is gone changes nothing in the window. A model that looks like an
  API key is not shown. The window of a tool sends `reload` to the dictation that `dictate-settings` is connected to.
- The window of a tool checks its file with the reader of the tool itself (`dictate-tool-config`), so it saves nothing that the
  program would refuse. A key of its file that the window does not know stops the save, as it stops the program.
- `dictate-settings` changes no setting of the palette or the diagnosis, and of the text actions only `terminal_classes`, which belongs to dictation. When it
  saves one of these sections, the switch and the other keys go along as it has read them, in `config` and in `base`: a daemon
  up to 0.4.0 does not know `base` and sets what is missing to its default. Its page Tools
  opens `dictate-actions settings`, `dictate-palette settings` and `dictate-diagnose settings`.
- `set_config` replaces only the sections that the request names; the settings window sends only those its user changed. With
  the optional object `base`, the same sections as the client had read them, only the fields that differ between the two
  change. So a change made by hand and taken over with `reload` stays, also if an open window still shows the older state. A field that has changed on
  both sides is treated as below: some lists go together, everything else is refused.
- Without a daemon the window reads the file again and writes only the changed fields. If the file has a mistake, it writes
  nothing and names the mistake. If the file is gone since the window read it, the window writes all of its settings to
  `config.toml`; if `dictate.toml` is gone, it writes nothing and says so.
- Switching a use of AI off is always possible, also while a model does not fit the server, except while the file has a mistake. Together with another change of the
  AI settings, everything is checked.
- Dictation reads its file again before it saves, `dictate.toml` under the lock, and writes only the fields that the request
  changes. A change made by hand without a `reload` stays and takes effect with the save. In the lists `blocklist`, `typing.keyboard_only_app_ids`,
  `vocabulary.terms`, `actions.terminal_classes` and `palette.project_roots` the entries that either side has added or removed go together; every other
  list is one field. If the request and the file have changed the same field in different ways, nothing is written, and the
  answer names the field and the file. To a request with `base`, dictation then takes the file over as with `reload`, so that Revert in the window shows what stands there. If the file has a
  mistake, nothing is written and the answer names it. With `config.toml` alone it is the same, and if that file is gone, all
  settings in effect are written.
- If `dictate.toml` is gone after dictation has read it, a `reload` and `set_config` are refused with a message that names the
  file, and the settings stay in effect: `config.toml` still holds the state before the new file. A restart does not
  start from `config.toml` either, as long as `dictate.toml.lock` has the mark; a file made by hand has none, then dictation starts from the files that are there. If `config.toml` alone is gone, a `reload` is refused as well and does not take the defaults;
  a save writes all settings in effect.
- Dictation refuses a changed setting of a tool once that setting has its own file, also while that file is lost (`set_config`
  answers with the name of the file).
