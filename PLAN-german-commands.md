# Plan: German commands, spoken punctuation, numbers and vocabulary

Status 17.12.2026: plan only, no code changed. Line references are to `main` at `73edf1e`.
Status 19.12.2026: G1 to G5 are done; the bar is measured in "Measured against the bar" (end of section 3) and in section 8.
Status 19.12.2026 (G7, parts 1 and 2): the CER of the bar is number-blind, the Whisper command prompt is measured and left off
("Re-measured with the number-blind CER", end of section 3, and D12); the full PolySchnack run (part 3, on the G6 state) is in "Part 3: PolySchnack through dictate" (end of section 3).
G6 (recognizer forms) is done in its PR (7.3).

Decision of 17.12.2026: dictate is built German-first, with Austria (AT) and Switzerland (CH) explicitly included.
English keeps working but is not promoted at first. This block moves forward in the roadmap and starts at the latest
right after Phase 1 (`PLAN-phase-1-core-split.md`). Recognition stays local and AI text improvement is optional, so the
local stage has to produce correct German text without any AI.

## 1. Current state

### 1.1 What the local stage does

The local final text lives in the crate `dictate-finish` since block 5b of Phase 1. `process`
(`crates/dictate-finish/src/lib.rs:149`) runs, in this order:

1. voice commands (`commands::apply`, `lib.rs:162`), only with `features.voice_commands` (default on);
2. vocabulary replacements (`lib.rs:182`, whole words, `crates/dictate-finish/src/vocabulary.rs`);
3. the profile of the focused app (`lib.rs:186`): strip punctuation, first letter case
   (`crates/dictate-finish/src/profile.rs`);
4. the AI step of the caller, only with an AI mode (`lib.rs:191`);
5. the trailing space (`lib.rs:202`).

The command stage (`crates/dictate-finish/src/commands.rs`):

- **Table** `COMMANDS` (`commands.rs:80`), 13 commands, each with German and English phrases:

  | Command | German phrases today | Effect |
  |---|---|---|
  | line break | neue Zeile, neuer Zeile, nächste Zeile, Neuzeile, Zeilenumbruch | `\n` |
  | paragraph | neuer Absatz, neuen Absatz, neue Absatz, nächster Absatz | `\n\n` |
  | comma | Komma | `,` |
  | period | Punkt | `.` |
  | question mark | Fragezeichen | `?` |
  | exclamation mark | Ausrufezeichen, Ausrufzeichen, Rufzeichen | `!` |
  | colon | Doppelpunkt | `:` |
  | semicolon | Semikolon, Strichpunkt | `;` |
  | hyphen | Bindestrich | `-` without spaces |
  | delete last word | lösch/lösche/löscht das letzte Wort, letztes Wort löschen | removes a word |
  | scratch | alles löschen, lösch alles, lösche alles | discards the dictation so far |
  | undo | rückgängig, rückgängig machen, mach das rückgängig | deletes the previous dictation, only alone |
  | literal | wörtlich | types the next word or command phrase as it is |

- **Languages:** German and English phrases are always active together, whatever `language` says (`phrases()`,
  `commands.rs:159`, chains `de` and `en`). The default `language` is `"de"` (`src/config.rs:752`). There is no notion
  of Austria or Switzerland anywhere in the stage.
- **Matching:** longest phrase first, case and edge punctuation ignored (`commands.rs:169`). `phrases()` rebuilds and
  sorts the whole table on every call (`commands.rs:281`).
- **Whisper interplay:** a punctuation command replaces a mark Whisper set before it, marks Whisper hangs on a command
  word are dropped, a mark before a line break is kept (module header, `commands.rs:27`).
- **The only ambiguity rule:** a single-word punctuation command right after an entry of `ARTICLES` stays a word
  (`commands.rs:126`, used at `commands.rs:295`). The list mixes German and English articles.
- **Glued commands:** `…ausrufezeichen` and `…fragezeichen` at the end of a word are split off (`GLUED`,
  `commands.rs:123`); `…punkt` and `…komma` are deliberately not.
- **Marks from commands** carry the private-use marker `KEEP` (`lib.rs:96`) so a second command and the profile
  `punctuation = "strip"` leave them alone.
- **Numbers, dates, times, currencies, units:** not handled. Number words stay words, digits stay digits.
- **Vocabulary:** only the user's own `vocabulary.replacements` and the Whisper prompt terms. There is no built-in list
  for AT or CH words, Denglisch spellings or abbreviations.
- **GUI copy:** the settings page shows its own copy of the table (`src/gui/pages/commands.rs:33`), kept in sync by the
  test `gui_fallback_table_in_sync` (`commands.rs:539`).

### 1.2 How it is tested

- **Unit tests** in `commands.rs` from line 359: `acceptance_sentence` (372), `real_whisper_outputs` (378, outputs of
  large-v3-turbo on synthetic sentences), `undo_only_alone` (408), `scratch_and_delete` (417),
  `no_doubles_and_combinations` (426), `whisper_mark_before_line_break_stays` (434),
  `whisper_mark_before_paragraph_stays` (469), `whisper_mark_before_break_english` (486),
  `spoken_comma_survives_markers` (504), `nouns_after_articles_stay_words` (513), `umlauts_and_case` (520),
  `literal_takes_whole_phrase` (526), `plain_text_unchanged` (532), and the two table tests (539, 550). They run in the
  step `unit` of `scripts/check.sh` and in the CI job `unit`.
- **Pipeline tests** with `Config` stay in the root crate (`src/pipeline/mod.rs`, `tests/characterisation_pipeline.rs`,
  `tests/daemon_pipeline.rs`).
- **Speech test** (`tests/speech_testset.rs`, step `speech`, local only, GPU): 18 read sentences
  (`tests/speech/testset.tsv`). Two of them test commands (t11, t12, hard check `marks` in
  `tests/speech/thresholds.tsv:41`). t04 (numbers, date, time, money) has no expected text, so number formatting is
  checked nowhere. The CER of this test maps digits back to German number words (`words`, `tests/speech_testset.rs:289`;
  `de_cardinal` 221, `de_ordinal` 235), so it is neutral to number formatting.
- **Benchmark** `dictate bench` (`src/bench.rs`): CER and WER with its own normalisation (`normalize_text`,
  `src/bench.rs:307`): lowercase, punctuation dropped, digits not mapped. On the same 18 recordings it gave 8.7 % CER for
  Whisper on 13.12.2026 (`PLAN-features.md:683`), while the speech test's total threshold is 4 %. The two numbers are
  not comparable because the normalisations differ.

## 2. Known gaps

### 2.1 The run of 17.12.2026

The second text-improvement run of 17.12.2026 fed the scripted spoken form of 18 command sentences (Daniel's test
dictations of December, text only, no recognizer) through `process` with voice commands on and nothing else. Raw data
and transcripts stay private; only counts and classes are given here.

- **What 17.2 % is:** the word edit rate with punctuation removed, 41 word errors on 238 reference words. It is not a
  "command error rate". With punctuation as tokens it is 18.4 %. Exactly right: 5 of 18 sentences. The AI step after
  the local stage reached 3.4 to 4.2 % (11 to 12 exact sentences).
- **Errors by class** (word errors without punctuation; a sentence can fall into several classes):

  | Class | Sentences | Word errors | Share |
  |---|---|---|---|
  | number words not written as digits: amounts with currency, decimal comma, ordinal dates, year, time, phone number, document number | 8 | 32 | 78 % |
  | `Klammer auf` / `Klammer zu` unknown | 1 | 4 | 10 % |
  | stage direction of the script read as text (artefact of the test data, not of the stage) | 1 | 3 | 7 % |
  | `Punkt` at the end not a command after the verb particle `an` | 1 | 1 | 2 % |
  | `Sankt` not abbreviated to `St.` in a place name | 1 | 1 | 2 % |
  | `Punkt` inside a domain name typed as a sentence end (`name. At`) | 1 | 0 | only visible with punctuation and case |
  | next line capitalised after a salutation ending in a comma and a paragraph | 1 | 0 | only visible in exact match |
  | `Strich` between two numbers not a hyphen | 1 | inside the number row | |

- **Cause of the "Punkt at the end" gap:** not a missing comma. The German verb particle `an` ("wir kommen später an Punkt")
  matches the English article `an` in `ARTICLES` (`commands.rs:126`), so `Punkt` is read as a noun. The mixed
  German and English lists are the defect.

### 2.2 Further gaps found in the code

Items 1 to 6, 9 and 11 are concrete wrong outputs of today's code, derived by reading `apply` (`commands.rs:279`); G1
turns each into a test row.

1. **Swallowed sentence start by `alles löschen`.** The scratch command matches anywhere. "Wir müssen alles löschen,
   was alt ist." types only "was alt ist.": everything before the phrase is lost.
2. **Multi-word commands ignore articles.** "Die neue Zeile ist leer" becomes `Die` + line break + `Ist leer`; the
   article rule only covers single punctuation words (`commands.rs:294`).
3. **Article plus adjective.** "Das ist ein großes Fragezeichen" becomes "Das ist ein großes?"; the rule looks only one
   word back.
4. **`Komma` between numbers** becomes a list comma: "sieben Komma zwei" gives `sieben, zwei`.
5. **English single words active in German:** `period`, `colon`, `dash`, `comma`, `undo` match in German dictation, and
   `a`, `an`, `the` block German commands (2.1).
6. **Missing commands:** Gedankenstrich, Anführungszeichen, Klammer, Auslassungspunkte, Schrägstrich, and the Austrian
   `Beistrich` for the comma.
7. **No region:** no `ß` to `ss` for Switzerland, no Swiss quotation marks `« »`, no number format per region.
8. **Profile strip and formatted numbers:** `punctuation = "strip"` (terminal profiles) removes every mark without
   `KEEP` unless it sits between two letters or digits (`strip_punctuation`, `crates/dictate-finish/src/profile.rs:106`).
   `1.234,50` survives, but the dot of an ordinal date (`5. Mai` becomes `5 Mai`) and of an abbreviation (`St.`) does
   not, so number formatting and abbreviations have to mark their characters with `KEEP` like commands do.
9. **Capitalisation after a break** is unconditional (`line_break`, `commands.rs:241`), and the existing test
   `whisper_mark_before_paragraph_stays` (`commands.rs:476`) expects `Herren,\n\nIch`, which German letter style writes
   `Herren,\n\nich`. Rule and test have to change together (decision D6).
10. **Cost:** `phrases()` allocates and sorts the table on every dictation; it should be built once.
11. **A determiner used as a pronoun before a command.** "Ich nehme das Punkt" stays `Ich nehme das Punkt`, because
    `das` is in `ARTICLES`. Grammatical gender solves part of it: `Punkt`, `Doppelpunkt`, `Strichpunkt` and
    `Bindestrich` are masculine, so `das Punkt` cannot be a noun phrase. For neuter command words (`Komma`,
    `Fragezeichen`, `Ausrufezeichen`, `Semikolon`) "Was ist das Fragezeichen" stays ambiguous; that is a limit of the
    rules (5.1).

## 3. The measurable bar

"Perfect" is replaced by five numbers. Each has one named data set, one normalisation and one owner step.

| # | What | Data | Metric and normalisation | Today | Target |
|---|---|---|---|---|---|
| B1 | commands, punctuation, numbers on the fixed list | public synthetic German set (section 6), DE, AT and CH rows | exact string equality of the typed text, `KEEP` removed | not measured (set does not exist) | **100 % of rows exact**, gate in `unit` and CI |
| B2 | the same on Daniel's dictations | private, the 18 scripted command sentences of run 2, text only | as in run 2: word edit rate without punctuation, word edit rate with punctuation tokens, exact sentences | 17.2 %, 18.4 %, 5 of 18 | **≤ 2.5 %, ≤ 3.0 %, ≥ 16 of 18** (better than the AI result of run 2 without AI; 17 of 18 if D3 groups phone numbers; the stage-direction sentence cannot pass while its script holds the direction) |
| B3 | recognition plus local stage, CER | Daniel's speech set (18 recordings, step `speech`); PolySchnack German (207 samples); Daniel's December dictations once recorded | CER with the normalisation of `tests/speech_testset.rs` (`words`: lowercase, punctuation and fillers removed, digits mapped to German number words) and, since G7, **number-blind** (`words_blind`: every number expression is one mask word, so formatting and grouping of numbers cost nothing and the number items stay the measure for numbers); the plain CER stays as a second column; pooled over the set | speech set: total threshold 4 %; PolySchnack: no measurement through dictate (proxy below) | speech set **≤ 4 % total, no sentence over its threshold** (today's thresholds); PolySchnack: **local stage adds ≤ 0.1 points** over the raw engine output of the same run, and **≤ 6.5 % with Parakeet v3 int8** (what dictate ships) and **≤ 9.0 % with Whisper large-v3-turbo** (both decided by Daniel on 19.12.2026 after M2: the int8 build measured 5.86 % raw through dictate, Whisper 6.78 %; the provisional 5.0 % came from the proxy below, another runtime with fp32); December dictations: provisionally **≤ 5 % total** (the per-sentence default of `tests/speech/thresholds.tsv`; confirmed or replaced after M5) |
| B4 | no swallowed sentence start | B1 set; speech set | B1: first word of every row without an editing command equals the expected first word; speech: new hard check `start` (first expected word present) on all 18 sentences, majority rule | B1: two known failures (2.2 items 1 and 2); speech: checked on t01, t02 and t13 only (`ends`) | **0 failures** in both |
| B5 | latency of the local stage | 300-word synthetic dictation, release build, blub (i7-7700K) | p99 wall time of `process` without AI over 1,000 runs | not measured | **≤ 1 ms p99** |

Notes on the bar:

- **Why CER does not measure this block.** Both normalisations in the repo drop punctuation, and the speech test maps
  digits to words, so commands and number formatting are invisible in CER. CER only guards that the stage does not
  damage words (B3); correctness of commands and numbers is exact match (B1, B2).
- **PolySchnack proxy:** a private measurement of 17.12.2026 outside dictate's pipeline (other runtime, mean per sample,
  the benchmark's own normalisation) gave a CER of 4.6 % for Parakeet v3 ONNX and 8.9 % for faster-whisper
  large-v3-turbo on the 207 German samples. These are orientation values only. `PLAN-features.md:693` records that
  dictate itself has not been measured on PolySchnack; that stays open measurement M2.
- **Command accuracy with recognition errors** (audio of the December dictations): every spoken command and every
  number expression in the reference counts as one item; target **≥ 95 % of items exact**. Today unknown (M5).
- **Where measured:** B1 and B4 (text) in `unit` (CI); B3 speech set and B4 `start` in `speech` (local, GPU);
  B2, PolySchnack and December dictations in a private run with the text harness of run 2 and the speech tooling,
  numbers only into the PR; B5 in an ignored test of the crate, number into the PR.

### Measured against the bar (G5, 19.12.2026)

Tree of `main` `7aec105` plus the G5 changes (code commit `c2f346b`), on blub (RTX 3060, i7-7700K), no AI. Whisper is
`ggml-large-v3-turbo-q5_0` (the shipped default) unless a line says otherwise, Parakeet is `parakeet-tdt-0.6b-v3-int8`,
the region is DE unless named. Of the private recordings only numbers are given.

Regions. Since 19.12.2026 `auto` falls back to the time zone (Daniel's decision, commit "Switch the time zone fallback of
region auto on"), so the service on this machine (locale `en_US`, zone Vienna) writes **AT**. The measurements of this
table ran before that switch with the region pinned or explicit, so each part is named: B1 and B2 cover DE, AT and CH
(B2 gives DE and AT); B5 covers DE, AT and CH; the synthetic audio set runs one daemon per region; the December
dictations and the PolySchnack clips give the same stage text in DE and AT for every sentence and clip (checked on the
raw texts, 18 and 68); the speech set was measured in DE (pinned, the expected texts hold the DE forms) and again in AT
with `DICTATE_SPEECH_REGION=AT` after the switch: Whisper 0.17 % total CER, 18 of 18 sentences, 0 of 54 runs with a
hard-check failure; Parakeet 1.89 %, 18 of 18, the same 12 of 54 runs with a different first word in the same four
sentences as in DE.

| # | Target | Measured | Verdict |
|---|---|---|---|
| B1 | 100 % of rows exact | 367 of 367 rows exact, 943 runs in DE, AT and CH (`unit`, the CI gate) | met |
| B2 | ≤ 2.5 %, ≤ 3.0 %, ≥ 16 of 18 | AT: 1.3 %, 1.7 %, 17 of 18. DE: 2.1 %, 2.4 %, 16 of 18 (2 word errors in the number class: an Austrian mobile number stays one digit string in DE, 4.3; the other 3 are the stage direction of the script) | met |
| B3 speech set | ≤ 4 % total, no sentence over its threshold | Whisper: 0.97 % total, 18 of 18 sentences pass (3 runs each, majority). Parakeet (own file, limit 5 %): 2.58 %, 18 of 18 | met |
| B3 PolySchnack | the stage adds ≤ 0.1 points to the raw CER; ≤ 5.0 % (Parakeet fp32 encoder, decided 20.12.), ≤ 6.5 % (Parakeet int8 encoder, decided 19.12.), ≤ 9.0 % (Whisper) | Stored transcripts of stage 2, 205 German samples, other runtime: Whisper 6.37 % → 6.37 % (+0.00), Parakeet 4.33 % → 4.88 % (**+0.55**). Through dictate, every third clip (68): Whisper 6.78 % → 6.78 % (+0.00); Parakeet 5.86 % → 7.34 % (+1.49, both clips that got worse are serial numbers, normalisation artefact, M2) | Whisper met (limit 9.0 % confirmed). Parakeet: **miss** as measured (+0.55 stored, +1.49 live), every worse sample is an artefact of the normalisation, 0.03 points are real; the limit for Parakeet int8 is **≤ 6.5 %** (decided by Daniel 19.12.2026, M2; it stays in force for int8, while the fp32 encoder has ≤ 5.0 % since 20.12.2026, see "Parakeet fp32 encoder follow-up"); the live 7.34 % is above it, 5.86 % without the two artefact clips; follow-up G6, G7 (G7: number-blind CER, below) |
| B3 December dictations | ≤ 5 % total CER; ≥ 95 % of items exact | Whisper turbo (the installed `ggml-large-v3-turbo.bin`): CER 5.53 % (raw 10.99 %), items 49 of 52 = 94.2 %. Whisper q5_0: 5.53 %, 48 of 52 = 92.3 %. Parakeet: 4.78 % (raw 14.25 %), 44 of 52 = 84.6 % | CER: Whisper 5.53 % **miss** (1.11 % without one phone number, see M5), Parakeet met. Items: **miss** for all three |
| B4 | 0 failures in text and speech | Text: 0 of 367 rows lose a first word (`german.rs`). Speech set, `start` on all 18 sentences: Whisper 0 of 54 live runs (and 0 of 193 runs in the logs of past runs) lose or change the first word; Parakeet 12 of 54 runs differ in 4 sentences, every time a misheard word, never a lost one. Synthetic audio, `start`: 59 of 61 rows for each engine, the 2 misses are recognition errors | met for lost starts; the misheard first words are listed (M3, `german-known-misses.tsv`) |
| B5 | p99 ≤ 1 ms | 300 words, 1,000 runs, release build, 8 measurements (G3 text, G4 text in DE, AT, CH, two runs each): p50 188 to 235 µs, p99 252 to 775 µs | met |

Misses and their follow-ups: M2 (Parakeet adds 0.55 points), M5 (items and the December CER), the 30 known misses of the
synthetic audio set (M1); blocks G6 and G7 in 7.3. After G6 and its review the known-miss file holds 19 lines (6 Whisper, 13
Parakeet), each with its cause again; B1 has 408 rows, 1,021 runs exact.

### Re-measured with the number-blind CER (G7, 19.12.2026)

Part 1 of G7. The CER of `tests/speech_text/mod.rs` has a second form, `char_errors_blind` (`words_blind`): after the normalisation of
`words`, every number expression is one mask word, whatever it looks like (digits, number words, a phone number grouped differently, a
year as `2020` or `zwanzig zwanzig`, `und` and `Komma` between numbers, `eine Million`, ordinals, `euro und # cent` read as `euro #`).
A number word the recognizer misspells (`zweundzwanzig`, `tausendweihundert…`) counts as a number as long as every part is at most
one edit from a real one, the whole word is within `spelling_budget` edits and at least one part is spelled right (so `lieben`,
`wundert`, `verdacht` stay words); otherwise it would cost its whole length against the mask where the plain CER charges one letter.
**This tolerance decides one verdict:** with exact spelling only, the Parakeet int8 live figure of the 68 PolySchnack clips is
6.59 % (above the limit of 6.5 %) and the Parakeet speech set of the G5 run in DE 7.69 % (above 4 %); with the tolerance 6.26 % and
2.56 %. No word of the references is masked by the tolerance alone (checked on the 205 PolySchnack references, the 18 December
references, the 18 sentences of the speech set and the 367 expected texts of the synthetic set: 0 words; a reference typo in one
PolySchnack clip, `dreihundertfünfzeigen`, is no longer counted). The bare article `ein`/`eine` and words that only start like a number (`Zweier`, `Achtel`, `einzig`, `Viertel`) stay words.
What a number is spelled like is measured by the number items (13 in the December set), not by this CER. Both columns are reported
(`cer_blind` and `total_blind` in the TSV of `speech_testset` and `speech_german`, `speech_german` in the console); the thresholds of
`tests/speech/thresholds.tsv` stay on the plain CER, so no gate got looser. The mask also shrinks the denominator (number characters are
easy ones), so a text without a number error can show a slightly higher blind rate (Parakeet, 68 PolySchnack clips: 5.86 % → 6.26 %, the number characters it loses were easy ones).

Same tree for every row of Whisper (`ggml-large-v3-turbo-q5_0`, the shipped default) of this table: `main` `95c2286` plus the G7 test
changes, region DE pinned, no AI, prompt off. Rows marked "G5 run" are stored outputs of the G5 runs, scored again (no new GPU run;
the stage was the one of 19.12.2026 before G6). Private recordings: only numbers.

| Set | Engine | Plain CER | Number-blind CER |
|---|---|---|---|
| Speech set (18 sentences, 54 runs) | Whisper q5_0, this run | 0.39 % | 0.43 % |
| | Whisper q5_0, G5 run (DE; AT) | 0.97 %; 0.17 % | 1.07 %; 0.18 % |
| | Parakeet int8, G5 run (DE; AT) | 2.58 %; 1.89 % | 2.56 %; 2.07 % |
| Synthetic German set (61 rows) | Whisper q5_0, this run (1 run per row) | 19.06 % | 7.05 % |
| | Whisper q5_0, G5 run (124 runs) | 18.06 % | 6.18 % |
| | Parakeet int8, G5 run (125 runs) | 24.58 % | 11.80 % |
| December dictations, after the stage (18 recordings) | Whisper q5_0, 3 runs | 5.53 to 5.76 % | 1.28 to 1.55 % |
| | Whisper turbo `ggml-large-v3-turbo.bin`, G5 run | 5.53 % | 1.28 % |
| | Parakeet int8, G5 run | 4.78 % | 2.19 % |
| December dictations, raw engine text | Whisper q5_0, 3 runs; Parakeet int8, G5 run | 10.99 to 11.22 %; 14.25 % | 7.84 to 8.11 %; 12.94 % |
| PolySchnack, 205 stored transcripts, other runtime, raw → after the stage | Whisper (faster-whisper turbo) | 6.37 % → 6.37 % | 5.03 % → 5.03 % |
| | Parakeet v3 fp32 | 4.33 % → 4.88 % | 4.21 % → 4.21 % |
| PolySchnack, 68 clips through dictate (G5 run), raw → after the stage | Whisper q5_0 | 6.78 % → 6.78 % | 4.94 % → 4.94 % |
| | Parakeet int8 | 5.86 % → 7.34 % | 6.26 % → 6.26 % |

The December dictations lose the phone number that made the plain CER miss the bar (59 of 73 character errors with Whisper): the CER
falls from 5.5 % to 1.3 to 1.6 % for Whisper and from 4.8 % to 2.2 % for Parakeet. In the PolySchnack clips the stage adds nothing to the
number-blind CER for either engine; the +0.55 and +1.49 points were the grouping of digit strings and amounts, as M2 said. The 4 characters
of the half-converted digit words (`01, sieben, zwei, …`) are invisible to the number-blind CER; they stay a defect for G6.

| # | Target | Number-blind measurement | Verdict |
|---|---|---|---|
| B3 speech set | ≤ 4 % total, no sentence over its threshold | Whisper 0.43 % (plain 0.39 %), 18 of 18 sentences pass (3 runs each); Parakeet from the G5 run: 2.56 % / 2.07 % (DE / AT) | met |
| B3 PolySchnack | stage adds ≤ 0.1 points; ≤ 6.5 % Parakeet int8 (decided 19.12.; the fp32 encoder has ≤ 5.0 % since 20.12.), ≤ 9.0 % Whisper | 68 clips through dictate: Whisper 4.94 %, Parakeet 6.26 %, the stage adds 0.00 points to both; 205 stored transcripts: 5.03 % and 4.21 %, +0.00; Parakeet is 0.24 points under its limit, and 6.59 % (over) with exact spelling of number words, see above | met on the 68 clips and the stored set with the tolerance for misspelled number words; the full run is in Part 3 below: Whisper met, **Parakeet int8 8.04 % miss** |
| B3 December dictations | ≤ 5 % total CER; ≥ 95 % of items exact | CER Whisper 1.28 to 1.55 %, Parakeet 2.19 %: **met**. Items (13 numbers and 39 commands) are unchanged by G7: Whisper 47 to 49 of 52 = 90.4 to 94.2 % (the prompts of D12 reach 96.2 to 100 %), Parakeet 84.6 % | CER met; items **miss** for both engines: the cause for Whisper is a command word it writes as a mark (`Doppelpunkt`, `Ausrufezeichen`, a second `Komma`, nothing the stage can read) and, in q5_0, two number items where Whisper writes digits (`halb 3`, `3 Wochen`) and the item wants the word (recognizer digits stay, 4.3); for Parakeet number words it misspells (G6, and the engine choice outside this plan) |
| B4 | 0 failures | not touched by G7 (the `start` check uses `words`, not the mask) | as in the table above |

### Part 3: PolySchnack through dictate (G7, 19.12.2026)

All 207 clips of the German PolySchnack set (`stufe2/de/audio`, public data, read in place, 1,220 s of audio) through the whole chain
with `private_set_over_pulse` (virtual Pulse source, own daemon, local stage on, no AI, region DE, prompt off), once per engine, on the
tree `main` `75e8c0a` (with G6) plus the G7 test changes: Whisper `ggml-large-v3-turbo-q5_0` (the shipped default) and Parakeet v3 int8
(`--features onnx`). The scored set is the 205 German clips as in M2 (the two English `fqs_en` clips are left out; with them in, the
figures are given too). The live typed text equals the text of the stage on the raw text in 205 of 205 clips for both engines.

| Engine | Plain CER, raw → after the stage | Number-blind CER, raw → after the stage | Limit | Verdict |
|---|---|---|---|---|
| Whisper q5_0, 205 clips | 6.68 % → 6.68 % (+0.00) | 5.45 % → 5.45 % (+0.00) | ≤ 9.0 % | **met**, the stage adds 0.00 |
| Parakeet int8, 205 clips | 7.79 % → 8.45 % (+0.66, 4 clips worse, none better) | 8.04 % → 8.04 % (+0.00) | ≤ 6.5 % (int8, decided 19.12.; the fp32 encoder has ≤ 5.0 % since 20.12.) | **miss** (known open gap); the stage adds 0.00 to the number-blind CER |
| Whisper, all 207 | 9.05 % → 9.05 % | 7.99 % → 7.99 % | | (the two English clips add 2.4 points for Whisper, 0.4 for Parakeet) |
| Parakeet, all 207 | 8.23 % → 8.87 % | 8.50 % → 8.50 % | | |

- **Why Parakeet misses:** the category `radio` (8 clips, 476 reference characters). Through dictate Parakeet int8 shares at most 2 words with the
  reference in each of the 8 clips (English-looking or unrelated text, for one clip an English sentence) and writes nothing for one; that is 359 of its
  998 number-blind errors (75 %). Without `radio` Parakeet has 5.35 % (met) and Whisper 4.42 %. The stored transcripts of fp32 in
  another runtime (4.21 %) get the same clips right (0 to 41 errors per clip), so the cause is the int8 model or the chain around it
  (Pulse, resampling, VAD, streaming), not the clips; it is **not diagnosed** here. The 68 clips of the G5 run (every third clip)
  held fewer of them, which is why they gave 6.26 %. Follow-up: a diagnosis of Parakeet on bandwidth-limited audio, which also bears on
  the fp32 CUDA design note (PR #89); the limit of 6.5 % for int8 stays as decided and is not met by int8 on the full set.
- **The stage adds to the plain CER of Parakeet** (+0.66 points, 4 clips: `zahlen_001`, `zahlen_002`, `zahlen_003`, `medizin_005`),
  but nothing to the number-blind one. Three are the number normalisation (a digit series spoken digit by digit and an amount typed as
  `243,50 €`, the stage output is right) and one is a number inside a sentence. One is a stage defect that the number-blind CER does
  not see: for `null eins sieben …` Parakeet writes `null ein sieben …` and the stage typed `null ein 723456789`, so a lone `ein`
  in a digit series is not read as `eins` (G6 reads `eins` and the commas, not `ein`). **Done (20.12.2026, rule `DigitEin`,
  numbers.rs):** a lone `ein` between two spoken digits is the digit 1 (`null ein sieben …` → `0172 3456789`), also before a pause
  comma (`null ein, sieben, …`) and as the first word of a piece after one; it is an article in every other place: at the start of a
  run, before a noun or a word that is no digit (`null sieben ein Mann`, `ein zwei Tage`), and the run is a digit string by the
  rules of 4.3 (zero-led, five digits, or four after a cue word). **Open, for Daniel:** a string that ends in `ein`
  (`… drei ein`) stays as it is, since the text cannot tell it from a count (`null sieben drei ein Mann`); the recommendation is to leave it
  until a recording shows Parakeet writing `ein` for a final `eins`. Tests: `a_lone_ein_in_a_digit_string_is_the_digit_one`
  (with the `eins` cases and the regression of the review of PR #95: `null eins, null zwei, null drei` stays `01, 02, 03`), rows `w42` to `w45`.
- Per category, Parakeet's other largest numbers of errors are `fqs_de` (120 of 940), `pa` (54), `film` (47); Whisper's are `radio`
  (150 of 476, the same category), `fqs_de` (99), `jura` (58).

### Parakeet fp32 encoder follow-up (20.12.2026)

The same 207 public clips went through `private_set_over_pulse` with a private PipeWire server, virtual source,
Silero VAD, local stage on, region DE, no AI or prompt. On the CPU build with ONNX, the automatic choice selected
the fp32 encoder (64,194 MiB total RAM) and kept the int8 decoder and joiner. The typed output matched the G7
harness applied to the raw text on all 207 clips. The int8 column below is the original Part 3 run.

| Set | Number-blind CER, int8 | Number-blind CER, fp32 encoder, raw → typed | Plain CER, fp32 encoder, raw → typed |
|---|---:|---:|---:|
| German, 205 (B3) | 8.04 % | **4.92 % → 4.92 %** (611/12,412) | 4.99 % → 5.28 % |
| Radio, 8 | 75.42 % (359/476) | 21.85 % → 21.85 % (104/476) | 21.71 % → 21.71 % |
| German without radio, 197 | 5.35 % | 4.25 % → 4.25 % | 4.36 % → 4.66 % |
| All 207 including two English clips | 8.50 % | 5.89 % → 5.89 % | 5.90 % → 6.18 % |

**B3 met.** The stage adds 0.00 percentage points to the German number-blind CER. This run also meets the earlier
5.0 % target by 0.08 points. **Decided by Daniel on 20.12.2026:** the B3 PolySchnack limit for Parakeet with the fp32 encoder
is **≤ 5.0 %** again (measured 4.92 %, met). The limit for the int8 encoder
(machines below 16 GiB of RAM) is unchanged at **≤ 6.5 %** (decided 19.12.2026); it measured 8.04 % on the same set, a **miss**,
recorded as a known open gap.
The radio improvement accounts for 255 of the 387 fewer errors. Part 3 and this run used separate captures and
different revisions of the text stage. The encoder isolation experiment (int8 decoder in both cases) also reduced
radio errors in direct file recognition, from 403 to 85.

On `radio_001` (4.788 s, four CPU threads), six alternating pairs of `dictate bench` runs gave the following
medians. The preview used the standard two-second window. The peak is sampled process RAM. The managed fp32
files had a valid verification receipt. Rehashing both on each process start took the median load to 11.1 s in
a separate six-pair run, so the daemon records the file identities after verification.

| Encoder | Load | Preview median | Preview p95 | Final pass | Peak RAM |
|---|---:|---:|---:|---:|---:|
| int8 | 1,158 ms | 143 ms | 179 ms | 267 ms | 1,497 MiB |
| fp32 | 1,528 ms | 181 ms | 222 ms | 285 ms | 2,480 MiB |

### Whisper command prompt (G7 part 2, 19.12.2026, measured only)

Question (Daniel, 19.12.2026): does an `initial_prompt` with the German command words reduce the commands Whisper drops (M5)?
**Nothing is switched on:** `initial_prompt` stays empty in the defaults and in every config; the measurement sets it per run with
`DICTATE_SPEECH_PROMPT` in the tests (`speech_testset`, `speech_german`, `private_set_over_pulse`), no product code changed. Whisper
`ggml-large-v3-turbo-q5_0`, region DE, no AI, the same build for every row. Two prompts, both under the 200 characters of
`PROMPT_MAX_CHARS`; P1 and P2 were written from the command list of 4.1 before the dictation texts were read, P3 afterwards to remove an overlap (below):

- **P1, word list:** `Komma, Punkt, Doppelpunkt, Ausrufezeichen, Fragezeichen, neue Zeile, neuer Absatz, Klammer auf, Klammer zu, Anführungszeichen.`
- **P2, example sentence:** `Sehr geehrte Frau Berger Komma neuer Absatz vielen Dank Punkt Wir melden uns Doppelpunkt morgen Ausrufezeichen Wie geht es Ihnen Fragezeichen Klammer auf bitte Klammer zu Anführungszeichen unten.`
  **Overlap with the December set:** 10 of its 16 non-command words occur in the December references and so do two of its phrases
  (`Sehr geehrte`, `Vielen Dank`, common letter phrases; the surname does not). Part of its gain may be priming of those phrases.
- **P3, example sentence without that overlap:** `Liebe Frau Meier Komma neuer Absatz der Wagen steht bereit Punkt Sind Sie später frei Fragezeichen Ich warte hier Doppelpunkt Montag Ausrufezeichen Klammer auf wichtig Klammer zu Anführungszeichen.`
  (197 characters; no phrase of two words and no content word in common with the references, only the function words `der`, `ich` and the
  salutation words `liebe`, `frau`).

December dictations, 3 runs each (range over the runs; items are the 39 command and 13 number items of M5; `start` is the first-word
check on the 18 sentences):

| Prompt | CER after the stage, plain | number-blind | Commands | Numbers | Items | `start` | Exact sentences | Command misses (runs) |
|---|---|---|---|---|---|---|---|---|
| off | 5.53 to 5.76 % | 1.28 to 1.55 % | 36 of 39 | 11 of 13 | 90.4 % | 18 of 18 | 6 of 18 | `Doppelpunkt`, `Ausrufezeichen`, `Komma` (3 of 3 runs each) |
| P1 | 5.76 to 10.16 % | 1.55 to 6.75 % | 38 of 39 | 11 of 13 | 94.2 % | 17 to 18 | 7 to 8 | `Komma` (2 runs), `Punkt` (1 run) |
| P2 | 5.61 to 5.69 % | 1.37 to 1.46 % | 38 to 39 of 39 | 12 to 13 of 13 | 98.1 to 100 % | 17 to 18 | 8 | `Komma` (1 run) |
| P3 | 5.69 % (3 runs) | 1.46 % | 38 of 39 | 12 of 13 | 96.2 % | 17 of 18 | 8 | `Komma` (3 runs) |

- The two number items that the prompt-off runs miss (all 3 runs, and one of them in the G5 run of the same model) are digits Whisper writes where the item wants the word (`halb 3`, `3 Wochen`); with P2 and P3 it writes the words in most runs, so part of the number gain is a change of Whisper's number style, not of the commands. The live text equals the text the current stage makes of the raw text in 18 of 18 sentences, so the stage did not change between the G5 and the G7 runs.
- With every prompt Whisper writes `Doppelpunkt` and `Ausrufezeichen` as words, so the stage can read them: the three command misses
  of M5 go away (P2: one `Komma` in one of three runs). The raw text gets worse as text (raw CER 11 → 20 to 24 %, number-blind 8 →
  19 to 24 %) because it now holds the command words instead of marks; that is what the stage is for, the CER after the stage is what counts.
- **P1 loses text in one run of three:** in one run the longest sentence (20.9 s) lost 13 of its 38 words, which gives the 10.16 %
  (number-blind 6.75 %). P2 had no such run in three.
- **The first word changes in some sentences with a prompt.** December: sentence 17 is heard differently in 2 of 3 runs with P1 and
  in 1 of 3 with P2, never with the prompt off; this is the `start` check 17 of 18. Speech set (54 runs, Whisper q5_0 DE, prompt
  off / P1 / P2): total CER 0.39 / 1.00 / 0.58 % (number-blind 0.43 / 1.10 / 0.64 %); first word kept 54 / 50 / 51 of 54 runs;
  sentences that fail: none / `t16` (3 of 3 runs, `Schreib mir` becomes `Schreiben wir`) / `t15` (3 of 3 runs, `Ignoriere`
  becomes `Ignorier`); the other words of these sentences are right. Neither prompt makes a lost first word, only a misheard one,
  which bar B4 counts as a difference.
- Speech set with P3 (54 runs): total CER 0.67 % (number-blind 0.73 %), first word kept 51 of 54.
- Synthetic German set (61 rows, one run per row, three runs; prompt off / P1 / P2, range over the three runs): `marks` ok 55 to 56 /
  55 to 56 / 56 to 57, `start` ok 58 to 59 / 60 / 59, exact text 34 to 35 / 35 to 37 / 40 to 41; plain CER 14.8 to 19.1 / 16.0 to 20.1 /
  13.1 to 16.5 %, number-blind CER 6.03 to 7.05 / 7.52 to 8.39 / 3.76 to 4.00 %. Against the known-miss file (which assumes the majority
  of three runs) a single run has 0 to 2 unexpected failures, also with the prompt off, so that gate does not apply to this
  comparison. P2 helps this set, P1 does not.
- Not measured: Whisper turbo `ggml-large-v3-turbo.bin` (fp16), Parakeet (takes no prompt) and latency (the prompt is a fixed part
  of the prompt the stream gives Whisper, `stream.rs`; no timing was taken).

Reading for D12 (decided by Daniel, see section 9): P2 brings the December items over the 95 % target (98.1 to 100 % against 90.4 %) at the price of one misheard first
word in sentence 17 and in two sentences of the read speech set (`t15`, `t16`), which fail the `start` check of B4 with the
prompt on. P1 is worse on every row of the comparison. The measurement is one speaker, one microphone and 18 dictations, so the effect is
a hint, not a result.

## 4. Scope of the block

### 4.1 Fixed command list

26 commands. "New" means not in the table today. AT and CH forms marked "verify" have to be checked against a public
reference (Österreichisches Wörterbuch, Duden, the Swiss Federal Chancellery's writing guidelines) in G2 before they go
into the table; an unverified form stays out.

**Punctuation and symbols (20)**

| # | Command | DE | AT additionally | CH additionally | Output DE/AT | Output CH | State |
|---|---|---|---|---|---|---|---|
| 1 | period | Punkt | | | `.` | `.` | exists |
| 2 | comma | Komma | Beistrich | | `,` | `,` | add `Beistrich` |
| 3 | question mark | Fragezeichen | | | `?` | `?` | exists |
| 4 | exclamation mark | Ausrufezeichen | Rufzeichen, Ausrufzeichen | | `!` | `!` | exists |
| 5 | colon | Doppelpunkt | | | `:` | `:` | exists; gender use in 4.6 |
| 6 | semicolon | Semikolon, Strichpunkt | | | `;` | `;` | exists |
| 7 | hyphen | Bindestrich | Trennstrich (verify) | | `-` glued | `-` glued | exists; plus `Strich` between two numbers (4.3) |
| 8 | dash | Gedankenstrich | | | ` – ` (U+2013, spaces) | same | new |
| 9 | opening quote | Anführungszeichen auf, Anführungszeichen unten, Anführung auf, Gänsefüßchen auf | | Gänsefüsschen auf | `„` | `«` | new |
| 10 | closing quote | Anführungszeichen zu, Anführungszeichen oben, Anführung zu, Gänsefüßchen zu | | Gänsefüsschen zu | `“` | `»` | new |
| 11 | opening bracket | Klammer auf, Klammer öffnen, runde Klammer auf | | | `(` glued right | same | new |
| 12 | closing bracket | Klammer zu, Klammer schließen, runde Klammer zu | | Klammer schliessen | `)` glued left | same | new |
| 13 | ellipsis | Auslassungspunkte | | | ` …` (U+2026) | same | new |
| 14 | slash | Schrägstrich | | | `/` glued | same | new |
| 15 | apostrophe | Apostroph | Hochkomma (verify) | | `'` glued | same | new |
| 16 | asterisk | Sternchen | | | `*` | same | new; gender use in 4.6 |
| 17 | underscore | Unterstrich | | | `_` glued | same | new; gender use in 4.6 |
| 18 | at sign | At-Zeichen, Klammeraffe | | | `@` glued | same | new |
| 19 | opening square bracket | eckige Klammer auf | | | `[` glued right | same | new |
| 20 | closing square bracket | eckige Klammer zu | | | `]` glued left | same | new |

**Layout (2):** 21 line break, 22 paragraph, phrases as today plus `Zeilenwechsel` (verify for CH). Their output is the
same in all regions.

**Editing (4), all existing:** 23 delete last word, 24 scratch, 25 undo, 26 literal. No new editing command is planned
in the repo; a "capitalise next word" command is a candidate for Daniel (D9), not part of the 26. Scratch gets a
context rule (5.3) so it cannot swallow a sentence start.

**Matching rules for all 26:** `ß` and `ss` match each other (`Klammer schließen` = `Klammer schliessen`), case and
edge marks are ignored as today, and a Whisper pause comma right before an opening bracket or quote and right after a
closing one is dropped (unlike before a line break, where it stays; `commands.rs:37`).

### 4.2 Language selection

German phrases and German context lists only in German dictation; English phrases and English articles only in
English dictation. With `language = "auto"` both tables stay active as today, but each context list is used only for
its own phrases. Whether multi-word English phrases (`new line`, `question mark`) stay usable in German dictation is
decision D1 (proposal: yes; single English words no).

### 4.3 Numbers, dates, times, units and currencies

Inverse text normalisation (spoken number words to digits) inside `dictate-finish`, deterministic, before the command
pass so that `Komma`, `Punkt` and `Strich` can see number context. Every character it produces carries `KEEP`. Digits
that the recognizer already wrote are never turned back into words; mixed forms (`19 Euro neunundneunzig`) are handled.
Recognizer digits otherwise stay as written, with two exceptions: amounts, percent and times are formatted (table below),
and since G6 Switzerland writes the recognizer's thousands groups with the apostrophe (next paragraph but one).

The stage has its own switch `features.format_numbers` (on by default; Settings › Voice commands › Numbers) and runs
with voice commands on or off (D11). With both on it runs right before the command pass, so rules 2, 4 and 7 of 5.1
see its numbers; with voice commands off it runs alone on the raw text; with numbers off the command pass sees the
words (`acht Uhr` stays words; rules 4 and 7 also read number words, rule 2 of `Punkt` and `Komma` needs the stage).

| Class | Spoken | Output DE/AT (default) | Output CH (default) | Decision |
|---|---|---|---|---|
| small cardinals 0–12 in running text | vier Tage | words stay | same | D2 |
| cardinals from 13 | fünfundvierzig | `45` | same | D2 |
| thousands, plain | zweitausendfünfhundert, achtzehntausend | `2500` (4 digits not grouped), `18.000` (grouped from 5 digits) | `2500`, `18'000` | D2 |
| thousands the recognizer wrote | `25.000`, `25 000` | as written | `25'000` (G6, decision of 19.12.2026) | |
| decimal comma | sieben Komma zwei | `7,2` | `7,2` | |
| amount with currency | tausendzweihundert Euro fünfzig | `1.200,50 €` | `CHF 1'200.50` (Franken, Rappen); euro as `EUR 24.90` (proposal of G3, not fixed by D2) | D2 |
| percent | fünfzig Prozent | `50 %` | `50 %` | D2 |
| units | sieben Komma zwei Kilometer | number formatted, unit word unchanged (`7,2 Kilometer`) | same | D2 |
| ordinal date | am zweiten Jänner, am fünften Mai | `am 2. Jänner`, `am 5. Mai` | same | |
| year | zweitausendachtundzwanzig | `2028` (never grouped) | same | |
| time with minutes | acht Uhr fünfzehn | `8:15` | `8.15 Uhr` (Federal Chancellery, Schreibweisungen Rn. 533; GTR Rz. 61) | D2 |
| full hour | vierzehn Uhr, acht Uhr | `14 Uhr`, `8 Uhr` (a time overrides the rule for small numbers) | same | |
| colloquial time | halb neun, viertel nach acht, dreiviertel acht | words stay | same | |
| digit string | null sechs sechs vier eins zwei drei vier fünf sechs sieben | AT `0664 1234567`, DE `0171 1234567`: one space after a mobile prefix of the region whose length fits its numbering plan; groups spoken after the prefix stay groups (`0664 12 34 56`); otherwise one digit string | own prefixes (`079 1234567`) | D3 |
| numbers with `Strich` | zweitausendachtundzwanzig Strich null fünf | `2028-05` | same | |
| version and address numbers | zwei Punkt eins | `2.1` | same | |

Month names include `Jänner` and `Feber` (AT) and are never replaced by `Januar` or `Februar`.

Phone numbers (D3, review of PR #81): each region groups only its own mobile prefixes, each with the lengths of its
numbering plan, the leading `0` included. DE: (0)15, (0)16 and (0)17 are the numbers for mobile services
(Bundesnetzagentur, numbering overview); (0)15 twelve digits („Länge der Rufnummernblöcke (Mobile Dienste)“), (0)16
and (0)17 eleven or twelve (the lengths in use; not in that list). AT: KEM-V 2009 § 61 (1), a three-digit mobile
code from 650–653, 655, 657, 659–661, 663–699 and seven to nine digits, so 11 to 13; ten digits are accepted as an
assumption for older numbers (not in § 61; the ranges hold no landline, so the grouping cannot show a wrong area
code; for Daniel). CH: `068`, `069`, `072`, `073`, `075` to `079`, ten
digits (BAKOM, SR 784.101.113/2.2, 5.5.3). The lists are not shared between DE and AT: a German prefix is the start of
Vienna numbers (`01 71…`) and every Austrian prefix the start of a German area code (`06502`, `0661`, `069`), at
overlapping lengths, and a wrong grouping shows a wrong area code. So until the region option (G4) the service, which
fills DE, writes an Austrian mobile number as one digit string.

Swiss time: the Federal Chancellery's „Schreibweisungen“ (2022), Rn. 533: „Zwischen den Stunden und den Minuten steht
ein Punkt (kein Doppelpunkt)“, examples `7.33 Uhr`, `14.30 Uhr`; its „Gesetzestechnische Richtlinien“ (GTR, 5 June
2026), Rz. 61, write „um 11.30 Uhr“. Euro in CH as `EUR 24.90` follows `CHF 24.90` and is a proposal of G3; D2 names
only francs.

In `auto` (4.2) the stage changes only spoken German number words; the recognizer's digits, `%` and `8.15 Uhr` stay as
they are, so English text keeps `1200 Euro` and `50%` (review of PR #81, S8). Digits beside a spoken `Komma`, `Punkt`
or `Strich` still join (`7 Komma 2` → `7,2`).

Recognizer digits in Switzerland (Daniel's decision of 19.12.2026, G6): with region CH, digits the recognizer already
wrote in thousands groups are put into the Swiss form, and only those: `25.000` → `25'000`, `1.250.000` → `1'250'000`,
`25 000` → `25'000`. A number counts when its first group has one to three digits without a leading zero and every
further group has exactly three, separated by `.` inside one word or by single spaces between words. They stay as
written: decimals (`1.250,5`), dates (`1.12.2026`), times (`8.15 Uhr`), version and section numbers (after `Version`,
`Release`, `Build`, `Update`, `v`, `Kapitel`, `Abschnitt`, `Ziffer`, `Artikel`, `Paragraf`), IPv4 addresses (four
groups of 0 to 255 without leading zeros, `192.168.100.200`), phone and code numbers (a leading zero, another digit
group joined before or after, or a cue word such as `Nummer` or `PIN` before them: `079 123 456`, `PIN 1.234`), a
number before `Uhr`, and anything inside a word, path, URL or code (`25.000er`, `/25.000/`, `` `25.000` ``). Digits
without groups stay too (`12000` is not grouped; only groups the recognizer wrote change). DE and AT keep the
recognizer's groups (`25.000`). In `auto` S8 holds: the recognizer's digits stay as written in CH too, so
`25.000` keeps its point there (decided by Daniel on 19.12.2026, section 9). Known residual risk (review of PR #95, N1 and
N4): a version or code number without a cue word before it reads as thousands groups (`Python 3.100` → `Python 3'100`,
`Postfach 8 000` → `Postfach 8'000`), and a currency glued to an odd word after a number is split (`zwei Euroeins Münzen`
→ `2 € eins Münzen`); both follow the rules above and are rare in dictation.

### 4.4 Austrian and Swiss vocabulary and spelling

- **Region option** DE, AT, CH (decision D5 for where it comes from). It selects the extra phrases of 4.1, the output
  forms of 4.1 and 4.3, and the spelling rule below.
- **CH spelling:** every `ß` in the final local text becomes `ss` (`ẞ` becomes `SS`), after the command pass and before
  the user's vocabulary, so the user's own replacements win.
- **Vocabulary is never "corrected" to German German.** The local stage does not touch `Jänner`, `Feber`, `heuer`,
  `Marille`, `Karfiol`, `Kren`, `Obers`, `Sackerl` (AT) or `Velo`, `parkieren`, `Spital`, `Trottoir`, `grillieren` (CH).
  The test set holds rows that prove these stay unchanged; the AI prompts are a separate question (D10).
- **Built-in abbreviations** from public place names: `Sankt` before a name of a built-in list of AT, CH and DE places
  becomes `St.` (St. Gallen, St. Moritz, St. Johann, …). No generic rule, because "Sankt Martin" as a feast stays.

### 4.5 Denglisch

- English loanwords and German verb forms (`gemergt`, `gepusht`, `upgedatet`, `Deployment`, `Meeting`) pass unchanged.
- A small built-in spelling list for German compounds with English parts that the recognizer splits: `E Mail` →
  `E-Mail`, `Merge Request` → `Merge-Request`, `Open Source` stays. On by default in
  German (D8); the user's vocabulary wins over it.
- English command words inside German text are handled by 4.2.

### 4.6 Gender forms

Never generated by the stage; written only when spoken. "Lehrer Doppelpunkt innen" → `Lehrer:innen`, "Lehrer Sternchen
innen" → `Lehrer*innen`, "Kolleg Unterstrich innen" → `Kolleg_innen`: the mark is glued on both sides only when the next
word is `innen`, which stays lowercase. The singular `in` is excluded, because "Folgendes Doppelpunkt in der Schule"
is an ordinary colon; spoken singular forms (`Lehrer:in`) are part of D4. A glottal-stop form the recognizer already wrote (`Lehrer:innen`)
stays as it is. Decision D4 (18.12.2026): yes, as described, implemented in G2.

## 5. Ambiguity

### 5.1 Approach: ordered context rules, no model

Each command word that is also a German noun or adverb gets an ordered decision list over at most three words of
context on each side; the first rule that fires decides; the last rule is "command". The lists are per language
(4.2). Proposal for `Punkt`:

1. `wörtlich` before it → word (exists).
2. Between two numbers (digits or number words) and the right one not followed by `Uhr` → glued `.` (`2.1`,
   `192.168.0.1`).
3. Before a top-level domain of a built-in list (`at`, `de`, `ch`, `com`, `org`, `net`, `eu`, `io`, `li`, …) and after
   a word without a mark → glued `.`, the domain stays lowercase, no capital after it.
4. Before a number followed by `Uhr` (`acht Uhr`, `acht Uhr fünfzehn`) → word (`Punkt 8 Uhr`). A bare number after
   `Punkt` does not count ("fertig Punkt zwei Dinge fehlen" is a sentence end).
5. In a fixed idiom of a built-in list (`Punkt für Punkt`, `ohne Punkt und Komma`, `der springende Punkt`, `auf den
   Punkt`, `toter Punkt`) → word.
6. After a German determiner, quantifier or contracted preposition (`der`, `die`, `das`, `den`, `dem`, `des`, `ein…`,
   `kein…`, `dies…`, `jed…`, `welch…`, `mein…`, `unser…`, `am`, `beim`, `im`, `vom`, `zum`) that agrees in gender with
   the command word, possibly with up to two adjectives between them (`ein großes Fragezeichen`) → word. An adjective
   is a lowercase word ending in `-e`, `-en`, `-er`, `-es` or `-em`; a capitalised word between them is a noun and
   ends the rule ("Ende des Satzes Punkt" stays a command). This relies on the recognizer's noun capitalisation;
   lowercase-only input falls back to one word of look-back. A neuter command word after `das` stays a word (11 in
   2.2): the known limit, documented by row a21.
7. After `zu`, `unter` or at the start of a dictation and before a number (`zu Punkt drei`) → word (agenda item).
8. Otherwise → command.

The same pattern covers `Komma` (rule 2 makes a decimal comma; 5 and 6 as for `Punkt`), `Strich` (only between two
numbers, otherwise a word: "unterm Strich"), `Klammer` (only with `auf`/`zu`/`öffnen`/`schließen`), `Zeile` and
`Absatz` (multi-word commands also respect rule 6: "die neue Zeile"), and `Doppelpunkt`, `Sternchen`, `Unterstrich`
(gender glue only before `innen`, 4.6). Scratch (`alles löschen`) counts only at the end of the dictation or when a sentence mark from the
recognizer follows it, and never after a modal verb (`müssen`, `sollen`, `kann`, …) or before a relative pronoun
(`was`, `die`, `der`, `das`); this closes the swallowed-start case of 2.2.

### 5.2 Latency

The rules look at a constant number of neighbours per token and use static lists; with the table built once (2.2 item
10) the stage stays linear in the number of words. Budget: B5, 1 ms p99 for 300 words. Not measured yet (M4); the
measurement before and after G1 goes into the PR.

### 5.3 Why not a small local model

- A token classifier for punctuation and commands would need an inference runtime. `scripts/deps-policy.txt:175-176`
  forbids `whisper-rs` and `ort` in `dictate-finish`, so a model would have to sit behind an interface in
  `dictate-engines` and be called by the service, a new cross-crate path in the middle of Phase 1.
- Size, latency on the CPU build and accuracy on Austrian and Swiss speech are unknown (M6); the rules cost nothing
  measurable and are fully testable.
- **Reconsider** only if B1 passes but B2 or the December dictations miss their target because of ambiguity errors
  that no rule can express; that would be a separate plan.

### 5.4 How a wrong decision shows up in tests

- **Minimal pairs:** every rule has at least two rows where the word is a command and two where it is a word, differing
  only in the context the rule reads (`… an Punkt` / `der Punkt ist`). A rule that fires too often or too rarely
  breaks one side of a pair.
- **Rule coverage:** a unit test switches each rule off in turn (a test-only switch) and requires at least one row of
  the set to fail; a rule that no row needs is dead or untested.
- **No-command corpus:** synthetic German sentences that use every command word as an ordinary word (`Punkt`, `Komma`,
  `Zeile`, `Absatz`, `Klammer`, `Strich`, `Zeichen`, `löschen`) must pass through unchanged; any change is a false
  positive and fails `unit`.
- **Speech:** t11 and t12 keep their `marks` check; G5 adds `marks` to t04 once its expected text exists.

## 6. Test set

### 6.1 Form and location

- File `crates/dictate-finish/tests/german/set.tsv`, read by `crates/dictate-finish/tests/german.rs` (licence header).
  Columns: `id`, `region` (`*`, `DE`, `AT`, `CH`, or a list), `class`, `input` (recognizer-like text), `expected`
  (`\n` for a line break, `<undo>` for undo), `decision` (D-ids the expectation depends on), `note`.
- Versioned: a header line `# version N (date)` and a change list at the top; ids are never reused or renumbered; a
  changed expectation raises the version. A changed decision updates all rows that name it.
- All sentences are synthetic, written for the set, or from public sources; no recordings and no transcripts of
  recordings, no real names. Inputs come in two forms where it matters: the literal spoken form (as Parakeet tends to
  write it) and a Whisper-like form with digits already written and pause commas.
- Rows with `region = *` run for DE, AT and CH; rows with a region run only there. A CH run of every `*` row also
  checks that no `ß` survives.

### 6.2 Seed rows (version 1)

Expected outputs follow the proposed defaults; rows tagged with a decision change if Daniel decides otherwise.

| id | region | input | expected | decision |
|---|---|---|---|---|
| p01 | * | Das ist erledigt Punkt | `Das ist erledigt.` | |
| p02 | AT | Das passt Beistrich danke | `Das passt, danke` | |
| p03 | * | Kommst du morgen Fragezeichen | `Kommst du morgen?` | |
| p04 | AT | Super Rufzeichen | `Super!` | |
| p05 | * | Bitte mitbringen Doppelpunkt Stifte Komma Papier | `Bitte mitbringen: Stifte, Papier` | |
| p06 | * | Es regnet Strichpunkt wir bleiben | `Es regnet; wir bleiben` | |
| p07 | * | die Bus Bindestrich Haltestelle | `die Bus-Haltestelle` | |
| p08 | * | Er kam Gedankenstrich viel zu spät Gedankenstrich doch noch | `Er kam – viel zu spät – doch noch` | |
| p09 | DE,AT | Sie sagte Anführungszeichen auf ja Anführungszeichen zu | `Sie sagte „ja“` | |
| p10 | CH | Sie sagte Anführungszeichen auf ja Anführungszeichen zu | `Sie sagte «ja»` | |
| p11 | * | Die Liste Klammer auf Stand Mai Klammer zu ist fertig | `Die Liste (Stand Mai) ist fertig` | |
| p12 | * | Ruf mich, Klammer auf, ab Montag, Klammer zu, wieder an. | `Ruf mich (ab Montag) wieder an.` | |
| p13 | * | Und dann Auslassungspunkte | `Und dann …` | |
| p14 | * | ja Schrägstrich nein | `ja/nein` | |
| p15 | * | wie geht Apostroph s | `wie geht's` | |
| p16 | * | max Unterstrich test | `max_test` | |
| p17 | * | info Klammeraffe beispiel Punkt org | `info@beispiel.org` | |
| p18 | * | siehe eckige Klammer auf Anhang eckige Klammer zu | `siehe [Anhang]` | |
| l01 | * | Hallo neue Zeile Welt | `Hallo\nWelt` | |
| l02 | * | Ende Punkt neuer Absatz weiter geht's | `Ende.\n\nWeiter geht's` | |
| l03 | * | Sehr geehrte Damen und Herren Komma neuer Absatz ich schreibe Ihnen | `Sehr geehrte Damen und Herren,\n\nich schreibe Ihnen` | D6 |
| l04 | * | Die neue Zeile ist leer | `Die neue Zeile ist leer` | |
| e01 | * | Das ist falsch lösch das letzte Wort richtig | `Das ist richtig` | |
| e02 | * | Alles Unsinn alles löschen | `` (empty) | |
| e03 | * | Wir müssen alles löschen, was alt ist. | `Wir müssen alles löschen, was alt ist.` | |
| e04 | * | rückgängig | `<undo>` | |
| e05 | * | Bitte wörtlich Punkt schreiben | `Bitte Punkt schreiben` | |
| n01 | DE,AT | Das kostet vierundzwanzig Euro neunzig | `Das kostet 24,90 €` | D2 |
| n02 | DE,AT | Die Miete beträgt tausendzweihundertfünfzig Euro | `Die Miete beträgt 1.250 €` | D2 |
| n03 | CH | Das Velo kostet zweitausendvierhundert Franken fünfzig | `Das Velo kostet CHF 2'400.50` | D2 |
| n04 | * | Die Strecke ist sieben Komma zwei Kilometer lang | `Die Strecke ist 7,2 Kilometer lang` | |
| n05 | * | Wir bleiben vier Tage | `Wir bleiben vier Tage` | D2 |
| n06 | * | Das Treffen ist um vierzehn Uhr | `Das Treffen ist um 14 Uhr` | |
| n07 | DE,AT | Der Bus fährt um acht Uhr fünfzehn | `Der Bus fährt um 8:15` | D2 |
| n08 | * | Wir treffen uns um viertel neun | `Wir treffen uns um viertel neun` | |
| n09 | AT | Das ist am zweiten Jänner | `Das ist am 2. Jänner` | |
| n10 | * | Am fünften Mai zweitausendachtundzwanzig geht es los | `Am 5. Mai 2028 geht es los` | |
| n11 | * | Sie ist neunzehnhundertneunundneunzig geboren | `Sie ist 1999 geboren` | |
| n12 | AT | Die Nummer ist null sechs fünf null neun acht sieben sechs fünf vier | `Die Nummer ist 0650 987654` | D3 |
| n13 | * | Ticket zweitausendachtundzwanzig Strich null fünf ist offen | `Ticket 2028-05 ist offen` | |
| n14 | * | Das sind fünfzig Prozent | `Das sind 50 %` | D2 |
| n15 | * | Version zwei Punkt eins ist fertig | `Version 2.1 ist fertig` | |
| n16 | DE,AT | Das kostet 24 Euro 90. | `Das kostet 24,90 €.` | D2 |
| n17 | * | Das ist der dritte Versuch | `Das ist der dritte Versuch` | |
| n18 | * | Es waren fünfundzwanzigtausend Leute da | `Es waren 25.000 Leute da` | D2 |
| a01 | * | Der Punkt ist wichtig | `Der Punkt ist wichtig` | |
| a02 | * | Wir treffen uns Punkt acht Uhr | `Wir treffen uns Punkt 8 Uhr` | |
| a03 | * | Wir kommen später an Punkt | `Wir kommen später an.` | |
| a04 | * | Die Seite ist beispiel Punkt at | `Die Seite ist beispiel.at` | |
| a05 | * | Das ist ein großes Fragezeichen | `Das ist ein großes Fragezeichen` | |
| a06 | * | Punkt für Punkt gehen wir das durch | `Punkt für Punkt gehen wir das durch` | |
| a07 | * | Wir kommen zu Punkt drei der Liste | `Wir kommen zu Punkt drei der Liste` | |
| a08 | * | Wir fangen um drei an Punkt danach essen wir | `Wir fangen um drei an. Danach essen wir` | |
| a09 | * | Es waren zwei Komma dann gingen wir | `Es waren zwei, dann gingen wir` | |
| a10 | * | Hier fehlt kein Komma | `Hier fehlt kein Komma` | |
| a11 | * | Unterm Strich passt es | `Unterm Strich passt es` | |
| a12 | * | Die Klammer hält nicht | `Die Klammer hält nicht` | |
| a13 | * | Der Doppelpunkt fehlt | `Der Doppelpunkt fehlt` | |
| a14 | * | Die Lehrer Doppelpunkt innen kommen | `Die Lehrer:innen kommen` | D4 |
| a15 | * | Die Lehrer Sternchen innen kommen | `Die Lehrer*innen kommen` | D4 |
| a16 | * | Die Kolleg Unterstrich innen kommen | `Die Kolleg_innen kommen` | D4 |
| a17 | DE | Das ist mein Dash Board | `Das ist mein Dash Board` | D1 |
| a18 | * | Wir sehen uns um 8 Uhr. Punkt. | `Wir sehen uns um 8 Uhr.` | |
| a19 | * | Ende des Satzes Punkt | `Ende des Satzes.` | |
| a20 | * | Ich nehme das Punkt | `Ich nehme das.` | |
| a21 | * | Was ist das Fragezeichen | `Was ist das Fragezeichen` | (limit of the rules, 2.2 item 11) |
| a22 | * | Das ist fertig Punkt zwei Dinge fehlen noch | `Das ist fertig. Zwei Dinge fehlen noch` | |
| a23 | * | Folgendes Doppelpunkt in der Schule | `Folgendes: in der Schule` | D4 |
| r01 | CH | Liebe Grüße aus der Straße | `Liebe Grüsse aus der Strasse` | |
| r02 | AT | Im Jänner und im Feber ist es kalt | `Im Jänner und im Feber ist es kalt` | |
| r03 | CH | Wir parkieren das Velo beim Spital | `Wir parkieren das Velo beim Spital` | |
| r04 | AT | Ein Sackerl Marillen und ein Becher Obers | `Ein Sackerl Marillen und ein Becher Obers` | |
| r05 | * | Wir fahren nach Sankt Gallen | `Wir fahren nach St. Gallen` | |
| r06 | * | Am Sankt Martins Tag | `Am Sankt Martins Tag` | |
| d01 | * | Ich habe den Branch gemergt und gepusht | `Ich habe den Branch gemergt und gepusht` | |
| d02 | * | Der Merge Request ist offen | `Der Merge-Request ist offen` | D8 |
| d03 | * | Ich schicke dir eine E Mail | `Ich schicke dir eine E-Mail` | D8 |

G1 to G4 grow the set: every command of 4.1 in every spoken form and region, each rule of 5.1 as minimal pairs, every
number class of 4.3 in both input forms, and the no-command corpus. The target size of version 1 at the end of G4 is
about 250 rows.

### 6.3 Running it

- **Text level (gate):** `crates/dictate-finish/tests/german.rs` runs inside the existing step `unit`
  (`cargo test --release` at the root; `dictate-finish` is a default member), so CI runs it in the job `unit` without
  change to `scripts/check.sh` or `.github/workflows/ci.yml`. Quick local run: `cargo test --release -p dictate-finish
  --test german`. On failure it prints id, class, input, expected and actual (synthetic text only) and a count per
  class; on success one summary line.
- **Audio level (local only, done in G5):** `scripts/synth-german-testset.py` reads the spoken rows of the set (no digit and
  no written mark in the input, no undo; per class and region group the first, the last and evenly spaced rows, 3 per class,
  10 for numbers, half for AT and CH: 61 rows, 205 s of audio) and writes `<id>.wav` and `index.tsv` into
  `$DICTATE_TEST_ROOT/audio/german/` (not in the repo, like the speech set). The ignored test `tests/speech_german.rs` runs it
  like `tests/speech_testset.rs`, one daemon per region, majority of 3 runs, under the step `speech` (after the speech
  set, only when the folder exists). Checks per row: `marks` and `start`; `exact` and the CER are reported. `marks` ignores
  one final period of the recognizer in a text that has none (the expected texts are what the stage writes for text without
  one). Failures that reproduce are listed with their cause in `tests/speech/german-known-misses.tsv`; a failure that is
  not listed fails the step. Voices and licences: M7.
- **Private sets** (B2, December dictations): run by nox with the text harness of run 2 and the speech tooling; only
  numbers go into the PR.

## 7. Placement and order

### 7.1 Crate

Everything belongs in `dictate-finish`: section 2.1 of `PLAN-phase-1-core-split.md` assigns "voice commands for text
input, punctuation, corrections, shortcuts, vocabulary prompt" to it, and its allow list in `scripts/deps-policy.txt:164`
needs no new entry (no new dependency: rules and lists are plain Rust and static data). New modules:
`crates/dictate-finish/src/{lang.rs, numbers.rs, rules.rs}`; the region becomes a field of `FinishOptions` (default
DE), filled by the caller in the `FinishOptions` literal at `src/pipeline/mod.rs:55`.

### 7.2 Conflicts with the running Phase 1 blocks

- **Block 6** (service on the core session) touches `src/daemon.rs`, `src/audio*`, `src/preroll.rs`, `src/simulate.rs`
  and `src/bench.rs`: no overlap. This block does not change `src/bench.rs` while block 6 owns it.
- **Block 7** moves `src/gui/**` and `src/config.rs` and changes one `include_str!` path in the test
  `gui_fallback_table_in_sync` (`commands.rs:539`, note N4). That is one line in the file G1 and G3 also edit: a
  mechanical rebase conflict for whichever merges second, nothing more. Any new command in `COMMANDS` needs the GUI
  copy in `src/gui/pages/commands.rs` updated (sync test), and the region option needs a configuration key, so new
  commands and the key wait for block 7. Extra spoken forms of existing commands do not: the GUI copy shows only the
  first German phrase (`table_json`, `commands.rs:353`).
- **Block 12** splits the configuration into `dictate.toml` and friends. The region key either lands before block 12
  starts (then block 12 carries it over like any key) or is added to block 12's key list; nox decides when scheduling.
- **Can start now:** G1 and G3. They touch only `crates/dictate-finish/**` (no new commands, no change to the sync
  test), the new test files, and the `FinishOptions` literal in `src/pipeline/mod.rs`.

### 7.3 Blocks

| # | Title | Depends on | Size (changed lines) | Model | Review |
|---|---|---|---|---|---|
| G0 | This plan | – | – | Opus | – |
| G1 | Test harness, language split, ambiguity rules, scratch guard | – (now) | about 800 | Opus | code review |
| G3 | Numbers, dates, times, currencies | G1 | about 1,000 (split into G3a numbers and G3b dates/times/currency if the estimate passes 1,500) | Opus | code review |
| G2 | New commands and AT/CH phrases in the table and the GUI copy | G1, Phase 1 block 7 | about 400 | Sonnet | – |
| G4 | Region option end to end, CH spelling, place and Denglisch lists | G2, G3, block 7, before block 12 | about 400 | Sonnet | – |
| G5 | Measurement against the bar, speech expectations, audio set | G4 | about 150 in the repo plus private runs (about 800 with the shared module, the audio test and the private runner) | Sonnet | – |
| G6 | Recognizer forms the stage does not read | G5 | about 400 | Opus | code review |
| G7 | Number-blind CER, Whisper command prompt, full PolySchnack | G5 (G6 for the last part) | about 150 plus private runs | Sonnet | – |

No block touches network, secrets, rights or units, so no security review. Every new `.rs` file gets the licence
header; no block logs text (the existing privacy tests stay green).

**G1: test harness, language split, ambiguity rules, scratch guard (start now).**
- Goal: `tests/german.rs` and `set.tsv` version 1 with the seed rows of 6.2 that do not need new commands, numbers or
  regions; German and English phrase and context lists separated (4.2); the decision lists of 5.1 for the existing
  commands; the scratch guard; multi-word commands respect rule 6; the verified extra AT and CH forms of existing
  commands (`Beistrich`, `Trennstrich`, …; source named in the PR); `phrases()` built once; `Region` in `FinishOptions`
  (only DE reachable from the service); the rule-coverage test and the no-command corpus; the latency test (B5,
  ignored).
- Files: `crates/dictate-finish/src/{commands,lib,lang,rules}.rs`, `crates/dictate-finish/tests/**`,
  `src/pipeline/mod.rs` (one field).
- Acceptance: rows p01–p06, l01, l02, l04, e01–e05, a01, a03, a05, a06, a08, a10, a13, a17–a22 green; all existing
  tests green except `whisper_mark_before_paragraph_stays`, which changes with D6; B4 text part 0 failures; latency
  before and after in the PR.
- Check: `DICTATE_TEST_ROOT=/home/data/stt-test scripts/check.sh --only fmt,xref,deps,clippy,unit`.

**G3: numbers (start after G1, before block 7 is fine).**
- Goal: `numbers.rs` per 4.3 for DE and AT (CH output behind the region, tested from the set), `KEEP` on every produced
  character, the number rules of 5.1 (`Punkt` 2, `Komma` 2, `Strich`), the time rule 4. Property test: for every n in
  0..=999,999 the German cardinal (generator as in `tests/speech_testset.rs:221`) converts back to n.
- Files: `crates/dictate-finish/src/{numbers,commands,rules}.rs`, `crates/dictate-finish/tests/**`.
- Acceptance: all n-rows and a02, a04, a07, a09, a11 green; profile `strip` keeps formatted numbers; B2 measured
  privately and reported (target after G3 alone: number class at 0 errors).
- Check: as G1.

**G2: new commands and regional phrases (after block 7 is merged).**
- Goal: commands 8–20 of 4.1 with their AT/CH forms, `ß`/`ss` matching, the pause-comma rule
  for brackets and quotes, the gender glue of 4.6; GUI copy updated; each AT/CH form checked against a public reference
  (source named in the PR).
- Files: `crates/dictate-finish/src/{commands,rules}.rs`, the GUI command page at its post-block-7 path, tests.
- Acceptance: all p-rows, a12, a14–a16, a23 green; `gui_fallback_table_in_sync` and `table_has_both_languages` green.
- Check: `scripts/check.sh --only fmt,xref,deps,clippy,unit,gui`.
- **Done (18.12.2026, PR for G2):**
  - Commands 8 to 20 with their DE phrases, glue rules and CH quotes; English phrases chosen for the table (the plan
    gave none): `en dash`; `open quote`, `close quote` (also `open quotes`, `begin quote`, `end quote`, `unquote`);
    `open bracket`, `open parenthesis` and `close …`; `ellipsis`, `dot dot dot`; `slash`, `forward slash`;
    `apostrophe`; `asterisk`; `underscore`; `at sign`; `open square bracket`, `close square bracket`. English quotes
    write `“` and `”` in every region. Extra German spelling: `At Zeichen`, `Anführung auf`/`zu`.
  - The CH forms `Gänsefüsschen auf`/`zu` and `Klammer schliessen` are not table entries: the matching rule folds `ß`
    and `ss` (phrases only, not number words), so they work in every region.
  - Pause comma: dropped right before an opening and a closing bracket or quote (p12 needs the one before the
    closing bracket, which the rule text of 4.1 does not name) and after a closing one. Only a recognizer comma:
    a spoken `Komma` carries `KEEP` and stays. A sentence mark the recognizer hung on the closing phrase
    (`Klammer zu.`) moves behind the closing mark instead of vanishing.
  - Rule 6 covers all new noun phrases (head noun = last capitalised word of the phrase; plural of `…zeichen` and
    `…chen`). `drei Punkte` was a phrase of 4.1 line 13 and is no command any more (review of PR #84, B1, decided by
    Daniel on 18.12.2026): "Er holte drei Punkte." lost words, and no guard separates the phrase from an ordinary noun
    phrase at the end of a sentence. Only `Auslassungspunkte` (and `dot dot dot`) types `…`; rows a81, a93, a103 to a107.
  - Gender glue (D4): `Rule::GenderGlue`.
  - R1: first fix and its replacement: see the S6/R1 bullet of the review fixes below (the German mobile list is
    back for every region). R4: `ein Uhr Problem` → `1 Uhr Problem` is what 4.3 defines (full hour, n47): pinned by n74. R2:
    pinned by a unit test: with numbers off, 4.3 says rule 2 needs the stage. R3: the plan does not define it.
  - Left out (not verifiable as regional, see the PR): `Trennstrich` (AT), `Hochkomma` (AT), `Zeilenwechsel` (CH).
    Verified: `Beistrich` (AT, Duden), `Rufzeichen` (AT, Duden), `Ausrufzeichen` (AT and CH, Duden). The last two
    stay in the German list of every region as G1 merged them; the 4.1 table lists them under AT.
  - **Review of PR #84 (18.12.2026), fixes in the same PR:**
    - S1: a gender mark needs a person noun before it (`Lehrer`, `Kolleg`, an ending `-er`, `-ent`, `-ant`, `-ist`,
      `-eur`, `-or`, `-ling`, or a short stem list; capitalised, or any word in lowercase-only input). `Hinweis
      Doppelpunkt innen bitte` and `Um acht Uhr Doppelpunkt innen` stay ordinary text. A recognizer pause comma before
      the command is dropped (`Die Lehrer, Doppelpunkt innen`). This narrows D4 as stated in 4.6; Daniel to confirm.
    - S2: after a closing quote the recognizer comma stays when an accompanying clause follows (the next word is
      lowercase and no conjunction: `„Ja“, sagte er.`); after a closing bracket it is dropped as before (p12). The
      grammatical comma after a bracket (`Wenn du Zeit hast (morgen) komm vorbei`) stays a known limit for G4 (q09).
      4.1 said "right after a closing one" without distinction; Daniel to confirm.
    - S3: the recognizer comma before a spoken dash is dropped (m08 changed); before an ellipsis it stays (for G4).
    - S4, S5, N2: no second period behind a quote that already ends with `.`, `?` or `!`; after `?“` and `!“` the next
      word keeps the recognizer's case; a `?` or `!` the recognizer hung on an ellipsis stays, a period goes.
    - S6/R1: pair collection no longer depends on the region. A group before a capitalised noun is a count and is not
      taken (also in a number that is still too short), and a collected number must have a length that some numbering
      plan allows (`06912345620` is no number). The German mobile list is back for every region, so a Vienna number in
      pairs stays one digit string in AT; Fulda, Frankfurt, Wels and Linz landlines followed by a count stay correct in
      every region (n75 to n82).
    - S7: the settings page names the other forms, the gender forms and the missing region; the README sentence fits.
    - S8: a command noun right after `mit`, `ohne`, `für` or `in` is a word (`Rule::Preposition`; not for line breaks).
      Numbers before a command noun (`Mein Kind hat drei Sternchen`) and a bare verb object (`Sie bekommt Sternchen`)
      stay known limits: `um acht Fragezeichen` is a real command.
    - N1: the English phrase of the dash is `en dash` (it types U+2013). N4: a closing quote follows its opening one.
      N5: the latency text holds quotes, brackets, a gender form, a slash and an ellipsis. N6: the English article
      rule covers the new multi-word phrases. N7 (`Klammer auf dem Tisch` at the start of a dictation) stays a limit.
  - **Re-check of PR #84 (18.12.2026), fixes in the same PR:**
    - I1: `Rule::Preposition` applies only to the G2 nouns and the hyphen. After `mit`, `in` or `für` a spoken
      `Punkt`, `Komma` or `Fragezeichen` stays a command, because `mit` is also the verb particle (`Kommst du mit
      Fragezeichen` → `Kommst du mit?`, rows a108 to a113). `Mit Punkt und Komma` → `Mit. Und,` stays the G1 limit.
    - S-a: the count guard of pair collection fires only for the first group, so `0171 12 34 56 70 Leute` keeps its
      number (n83 to n86); a number that is complete already refuses a count by its length.
    - S-b: no gender mark after a noun with `das`, `dem`, `im`, `am`, `ein…` and similar before it (`im Winter`, `das
      Zimmer`), after a short list of non-person nouns and first names (`Keller`, `Fehler`, `Peter`), and the stems
      `Köch` and `Beamt` are on the list (g17 to g24). `der` stays allowed (genitive plural). Everything else that ends
      like a person noun stays a limit.
    - N-a: `em dash` is a second English phrase of the dash; it types `–` like `en dash`.
    - Left for G4: a recognizer comma before a second opening quote (`rief sie „schnell“`), with q09.
  - For G4: R2 as a word rule, R3 (`im Jahr zwanzig dreißig Fälle` → `2030`), English quote glyphs per region
    (straight or typographic), whether the ellipsis and the dash may take a recognizer comma before them.

**G4: region end to end (after G2, G3 and block 7; before block 12 or inside its key list).**
- Goal: the region key (D5) in the dictation configuration and the settings page, CH spelling, Swiss outputs of 4.1
  and 4.3, the place list for `St.`, the Denglisch list (D8).
- Files: `crates/dictate-finish/src/{lang,lib,vocabulary}.rs`, the configuration crate of block 7, the settings page,
  tests, `README.md` (user text, English).
- Acceptance: all r- and d-rows for their regions; the whole set green in DE, AT and CH; B1 100 %.
- Check: `scripts/check.sh --only fmt,xref,deps,clippy,unit,gui`.
- **Done (18.12.2026, PR for G4):**
  - **Region key (D5):** `region` in the dictation configuration (`dictate-config`), next to `language`: `auto` (default),
    `DE`, `AT`, `CH`. `auto` follows the formats of the system locale (`LC_ALL`, `LC_MONETARY`, `LANG`, the first one set, review of
    PR #87 S1; the language of the messages does not count): `de_AT` is AT, `de_CH` is CH, anything else DE; `Region::from_locale`, a pure function; only `dictate-config` reads the environment). Deviation from
    the wording of D5: the stored default is the value `auto`, not a computed DE/AT/CH, so nothing is frozen into the file
    when the user never sets it, tests do not depend on the machine's locale, and an old file without the key loads
    unchanged. Only a deviation is saved. A change is live (no model reload). The service passes it into `FinishOptions`
    (`src/pipeline/mod.rs`, `Config::region()`); the settings page General › Region (combo, English hint, the automatic
    entry names the region the locale gives) round-trips it. The systemd unit sets no locale itself; the service gets it
    from the user manager, and without one the result is DE.
  - **CH spelling:** `crates/dictate-finish/src/spelling.rs`, after the command pass and before the vocabulary; `ß` → `ss`,
    `ẞ` → `SS`, in every dictation language. The user's key is also matched in the form the stages write it
    (`stage_keys`, the former `number_keys`), so a key with `ß` or `E Mail` still matches and the user's value wins.
  - **`St.` list:** `SAINT_PLACES`, 90 names (German dictation only). Source: the German labels of the municipalities of
    Austria, Switzerland and Germany in Wikidata (CC0), queried on 18.12.2026, then checked on 19.12.2026 against the
    official registers: the Gemeindeverzeichnis of Statistik Austria, the amtliche Gemeindeverzeichnis of the BFS and the
    Gemeindeverzeichnis of Destatis (review of PR #87, S2; the registers decide, only the names are used). A name is on
    the list when a register writes `St.` for a current municipality; that added nine names the labels had as `Sankt` or lacked
    (Sankt Paul im Lavanttal, Sankt Georgen im Lavanttal, Sankt Kanzian am Klopeiner See, Sankt Martin bei Lofer,
    Sankt Stefan-Afiesl, Sankt Aegidi, …) and removed one the register no longer has (`St. Ruprecht-Falkendorf`). Places a
    register writes `Sankt …` (Sankt Augustin, Sankt Goar, most of Styria) stay as spoken. Single-word names that are the
    given name of a saint with a feast (Martin, Peter, Florian, Oswald, Urban, Silvester, Gerold, …) are left out;
    only their long forms are on the list (`St. Martin im Innkreis`); the plan's own names Gallen, Moritz and Johann are
    on it. The bare `Johann` does not match before a place suffix, so `Sankt Johann im Saggautal` and `Sankt Johann in der
    Haide` stay (`St. Johann in Tirol`, `im Pongau`, `am Walde`, `am Wimberg`, `im Walde` have entries of their own).
    Known collisions: the Styrian Sankt Gallen and the Rhineland-Palatinate Sankt Johann are written out officially and
    become `St.` like the Swiss city and the Baden-Württemberg municipality. `ß` and `ss` match alike. The dot
    carries the command marker, so the profile `strip` keeps it.
  - **Denglisch list (D8):** `E Mail`, `E Mail Adresse`, `Merge Request`, `Pull Request` (plural endings attached), German
    dictation only. `E-Mail` is the Duden spelling; the two request compounds follow the same hyphenation and are not
    Duden entries. `Open Source`, loanwords and German verb forms stay.
  - **N-c:** the recognizer comma before an opening quote stays when it follows a closing quote with its accompanying
    comma and a clause of up to six words without a sentence mark (`„Komm“, rief sie, „schnell“.`, rows q11 to q16).
    q09 (a grammatical comma behind a closing bracket) stays a documented limit: it cannot be told from p12 by a local rule.
  - **Set:** rows r01-r30, d01-d11, q11-q16; the harness runs the stage behind the commands and a test checks that
    `process` gives the same text for every row; a row of every region holds in CH with `ss` for `ß`. Latency: M4 below.
  - **Left as limits (not defined by the plan):** R2 as a word rule, R3 (`im Jahr zwanzig dreißig Fälle`), English quote
    glyphs per region (always `“ ”`), the recognizer comma before an ellipsis (stays), `Sankt` before a place that is only
    written `St.` in the municipality's own usage (Sankt Peter-Ording). Not in this block: a switch for the Denglisch
    list (D8 says on by default; the user's vocabulary overrides it, with `features.vocabulary` on). Limits found in the
    review of PR #87: the Denglisch list also writes `Pull-Request` in an English sentence of a German dictation; after
    `„A“, sie sagte,` the comma before the next quote goes (a writer would put a colon; row q17); the page shows the
    locale of the settings window for `Automatic`, the service uses its own; `de_LI` (Liechtenstein, no `ß`, francs) is
    DE for `auto`, `region = "CH"` covers it; with two vocabulary keys of the same form in CH (`Straße`, `Strasse`) the
    key written like the text wins. The time zone fallback of `auto` (`Europe/Vienna` is AT, `Europe/Zurich` and
    `Europe/Vaduz` are CH, only without a German locale) is on since 19.12.2026 (`TIMEZONE_FALLBACK`, Daniel's decision,
    G5 branch): `Config::region()` and the settings window read `system_auto_region()`, `region_in` stays a pure function
    of the locale.

**G5: measurement against the bar (after G4).**
- Goal: B2 to B5 measured; t04 gets its expected text and `marks`; the new `start` check on all 18 sentences of
  `tests/speech/thresholds.tsv`; the synthetic audio set of 6.3; open measurements M1 to M5 closed or re-planned.
- Files: `tests/speech/{testset,thresholds}.tsv`, `tests/speech_testset.rs`, the audio test; numbers in this plan.
- Acceptance: the bar of section 3 met, or each miss listed with its cause and a follow-up block.
- Check: `scripts/check.sh --only fmt,unit,speech` under the host lock (GPU).
- **Done (19.12.2026, PR for G5):**
  - `start` check (column `check` takes several checks joined with `+`, `marks+start`); `start` on all 18 sentences of
    `thresholds.tsv`, and on the 14 sentences of `thresholds-parakeet.tsv` where Parakeet keeps the first word (t02, t09, t15,
    t16 mishear it in every run, header of the file). t04 has its expected text (`Am 23. Oktober 2026 um 14:30 kostet das
    Paket 1.249 €.`, section 4.3) and `marks`; a test checks that the spoken form gives exactly that text in DE and AT and that
    it has CER 0 against the spoken form, so the threshold keeps its meaning. The test pins `region = DE` (`auto` would follow
    the locale of the machine). Parakeet has no `marks` on t04: it misspells the number words and the stage cannot read them.
  - `tests/speech_text/mod.rs`: normalisation and checks shared by `speech_testset.rs` and `speech_german.rs` (moved, not
    changed).
  - `tests/speech_german.rs` and `scripts/synth-german-testset.py` (6.3), the known-miss file, the step `speech` in
    `scripts/check.sh`, `docs/agents/build-and-test.md`.
  - `private_set_over_pulse` in `tests/speech_german.rs`: recordings of a folder are read in place, raw and typed text of each
    go to a JSON lines file outside the repo (mode 0600), the output names ids and times only. It ran M2 and M5.
  - The private scoring (B2, M5, the stored PolySchnack transcripts) is a text harness and scripts outside the repo
    (`textverbesserung-2026-12/g5-b2/` of nox's archive); they use `tests/speech_text/mod.rs` for the CER, so the numbers
    here are the normalisation of the speech test.

**G6: recognizer forms the stage does not read (follow-up of G5, for Daniel to schedule).**
- Goal: the stage reads what the recognizers really write (M1, M2, `german-known-misses.tsv`): a command glued to the next
  word or to `innen` (`Zeilewelt`, `DoppelpunktInnen`), with a hyphen or a comma inside (`Ja-Anführungszeichen`,
  `Klammer, auf`, `löscht, das letzte Wort`), `bei Strich` for `Beistrich`, `Frankenfünfzig`, spoken digits separated by
  recognizer commas (today `null eins, sieben, zwei, …` becomes `01, sieben, zwei, …`, half converted: the only case where
  the stage made a text worse in M2), a recognizer comma before a spoken `Komma`, and the spoken `Komma` that the recognizer
  already wrote as a comma before a bracket or dash. Decision for Daniel: CH formatting of digits the recognizer wrote
  (`25.000` → `25'000`; 4.3 says recognizer digits stay).
- Size about 400 lines, Opus (rules and their tests), code review. Acceptance: every row of the known-miss file whose cause is
  a recognizer form passes or is explained again; B1 stays 100 %.
- **Done (19.12.2026, PR for G6):** each form has a rule of `rules::Rule` (so the rule-coverage test proves a row needs it),
  rows `w01` to `w40` of the new class `recognizer` in `set.tsv` (the input is the recognizer's text from M1, or a synthetic
  sentence of the same form; never synthesised as audio), and ordinary text that must stay unchanged in `no_commands.txt` and
  the unit tests.
  - `GluedWord`: `Zeile` glued to the next word after `neue`, `neuer`, `nächste` (`Zeilewelt`), never `Zeilen…` (the form
    of real compounds, `neue Zeilenlänge`); `Doppelpunkt`, `Sternchen`, `Unterstrich` glued to `innen`.
  - `HyphenGlue`: only the two forms M1 showed, `Anführungszeichen` after a hyphen and before `zu` or `auf`
    (`Ja-Anführungszeichen zu`) and `Ausrufezeichen` after a hyphen at the end or before a capital (`Hallo-Ausrufezeichen`);
    never inside a noun phrase (after a determiner, a number or a quantifier, or a determiner and one more word: `ein
    klares Ja-Ausrufezeichen`, `drei Riesen-Ausrufezeichen`). Other marks after a hyphen stay words (`Doppel-Schrägstrich`,
    `Rechts-Schrägstrich`). A split that gives no command is joined again as written.
  - `PhraseComma`: a recognizer comma after the first word of an opening bracket or quote phrase or a delete phrase
    (`Klammer, auf`, `löscht, das letzte Wort`). An opening phrase with the comma counts only when a closing phrase of its
    kind follows in the same sentence, before another opening phrase of its kind (`Achte auf Anführungszeichen, auf Kommas
    und auf Punkte` is a list), and not before a relative pronoun (`die Klammer, auf der …`). One pass from the end of the
    dictation finds the closers, so the stage stays linear. The delete phrase with the comma counts only where a scratch
    phrase counts (D7): at the end of the dictation or before a recognizer sentence mark (`Er löscht, das letzte Wort war
    richtig` is a clause). Never a closing or scratch phrase (`Den Rest lösche, alles andere bleibt`).
  - `BeiStrich`: `bei Strich` is a phrase of the Austrian comma (AT only, like `Beistrich`), not before a number (`bei
    Strich drei`); `bei Strich-` splits only before a lowercase word or the last word with a sentence mark (`bei
    Strich-Danke.`), so `bei Strich-Code` stays.
  - `DigitCommas`: spoken digits and phone groups go on across pause commas once the digits before the first comma are a
    digit string; a list (`zwei, sieben, neun`) and a lone `null,` are never touched, one digit before a noun is a count.
    This ends the half conversion of M2 (`01, sieben, zwei, …`).
  - `CommaBeforeKomma`: a pause comma right before or after a spoken `Komma` between two numbers (`sieben, Komma zwei` →
    `7,2`); the list guards read it too.
  - `GluedCurrency`: `Franken` or `Euro` glued to the cents after a number (`Frankenfünfzig`).
  - `DigitGroups`: a recognizer digit token right after another one is part of a digit sequence, no amount (`066 412 3456
    Euro` stays; before G6 it became `066 412 3.456 €`, and `25 000 Euro` became `25 0 €`).
  - `SwissGroups`: the decision on CH digits, rules and exclusions in 4.3.
  - `SaintForms` (`spelling.rs`): `St` without its dot before a listed place gets the dot (`St Gallen`), and `Sankt` glued
    to a listed place is split (`Sanktgallen`); both German dictation only, like the list.
  - `CommaBeforeBracket` (decision of Daniel, 19.12.2026, section 9): a comma right before an opening or closing bracket
    or a dash is dropped, the recognizer's and a spoken `Komma` alike (m01, m02, m13 changed). The text cannot tell a
    spoken `Komma` written as a comma from a pause comma: in the synthetic set no recognizer wrote a comma before an
    opening bracket, quote or dash without a spoken `Komma` (0 of 24 runs) and 9 of 11 with one; in Daniel's December
    dictations the one `Klammer auf` has no spoken `Komma` and all three engines wrote a comma before it (and before its
    `Klammer zu`).
  - Also explained again: a comma before a spoken break stays (l06, module header of `commands.rs`), `Zeilen…` compounds
    (Parakeet l01), a final `!` the recognizer writes (l01, r08), digits the recognizer writes for counted words (n69,
    4.3), a glued `…punkt` (`Gallenpunkt`, `Urpunkt`: `…punkt` ends real compounds, `GLUED`), and the mishearings.
  - `tests/speech_german.rs` has `german_replay` (no audio, no GPU): `DICTATE_GERMAN_REPLAY=<result file>` types the raw
    texts of a former run again with the stage of the tree and gives the live verdict.
  - Fixed on the way: the old glued rule (`GLUED`) turned `ein Riesen-Fragezeichen` into `ein Riesen-?`; after a hyphen
    the word now stays.
  - **Review of PR #95 (19.12.2026), fixed:** B1, the search for a closer per comma opener doubled with each opener; now one
    pass (200 openers without a closer: unit test and latency test). S1, `HyphenGlue` narrowed as above. S2, a closer of
    the same kind in the same sentence. S3, `DigitCommas` never bridges into a zero-led group (`null zwei`; a lone `null`
    between commas stays a digit) and not into a series that ends in `und` or `oder` and a number (`null eins, null zwei,
    null drei` stays `01, 02, 03` as before G6); the list check walks a series once. S4, `bei Strich-Code` stays, and `bei
    Strich` has the rule `BeiStrich`; the limit is the same noun as the last word with a sentence mark (`bei
    Strich-Code.` gives `, Code.` in AT), which the text cannot tell from the recognizer form `bei Strich-Danke.` (w11).
    S5, `SaintForms`. N3, the delete phrase with a comma only at a sentence end (Parakeet e01 is a known miss again).
  - **Result:** B1 407 rows, 1,018 runs exact in DE, AT and CH (40 new rows, 75 runs). Replay of the three recorded runs
    of M1 (124 Whisper, 123 and 125 Parakeet runs): the only rows whose typed text changed are the G6 forms; no new miss;
    13 known misses passed and were removed (Whisper n19, p02; Parakeet a14, e01, g12, g24, n03, n30, n85, n86, p02, p37, r30).
    17 stayed with their cause again: Whisper l01 (a final `!`), n69, r05, p21; Parakeet l01 (`Zeilenwelt`), l06, m01, m13,
    n43, p41 (a comma the recognizer writes in some runs), r05, r08, r25 (glued `Gallenpunkt` in half of the runs), r31,
    r32. The half conversion of M2 (`01, sieben, zwei, …`) no longer happens (rule `DigitCommas`, unit test).
  - **Live Whisper run** of the German set (q5_0, 61 rows, up to 3 runs): n19 and p02 pass; the four listed misses left
    fail as listed; one new miss, m13: Whisper now writes `gut, Gedankenstrich` (2 of 3 runs) where G5 saw the glued
    `gut,Gedankenstrich`, which passed only because the glued word was no command. It is the pause-comma decision above
    and is listed with that cause (18 lines). The speech set in the same step failed on t15 (`start`): Whisper wrote
    `Ignorier` for `Ignoriere` in 2 of 2 runs, in its raw text, which the stage does not change (M3 saw it in 1 of 193 runs).
    Parakeet had no live run: its removals rest on the replay of its two recorded runs.
  - **After the review:** the expectation of m01 and m13 has no comma (decision of Daniel). Parakeet m13 passes and is
    removed; Parakeet e01 is back (N3). Whisper m01 is listed now: Whisper drops the word `Klammer`, so its comma stays (it
    passed before only because the old expectation had that comma; `marks` does not count brackets). Whisper m13 stays
    for the comma Whisper glued to the command in G5 (`gut,Gedankenstrich`, no command); Parakeet m01 stays for a final `!`
    in two runs. 19 lines: Whisper l01, n69, r05, m01, m13, p21; Parakeet l01, l06, n43, e01, m01, p41, r05, r08, r25 (two
    checks), r31 (two checks), r32. B1 408 rows, 1,021 runs exact. Replay of the three recorded runs of M1: the rows whose
    typed text changed are the G6 forms as before, without Parakeet e01 (text again) and with Parakeet m01 (comma
    dropped); no failure outside the file. Latency (release): 200 comma openers without a closer (800 words) p99 0.74 to
    0.77 ms, 2,000 words with comma openers p99 1.4 to 1.6 ms, a comma series of 2,000 digit words p99 0.95 ms (1.19 ms as
    a list), linear (1,000 words take half). Before the fix the reviewer measured 16 openers at 15 ms on `37cd96d`, doubling
    with each opener.

**G7: measurement fixes (follow-up of G5).**
- Goal: (1) a CER that is blind to number formatting: mask numerals (digit strings and number words) on both sides, the
  number items stay the measure for numbers; today a phone number written as digits is read as a cardinal and costs 59 of
  the 73 character errors of the December set; (2) test whether a Whisper prompt with the command words reduces commands the
  recognizer drops (M5: `Doppelpunkt`, `Ausrufezeichen` and a second `Komma` were lost in Whisper's own output, not in the stage);
  that changes recognition and needs Daniel's decision; (3) the full 207 PolySchnack clips through dictate once the stage
  change of G6 is in.
- Size about 150 lines plus private runs, Sonnet.
- **Done (19.12.2026, PR for G7, parts 1 and 2; test code, documents and measurements only, no product code):**
  - `words_blind` and `char_errors_blind` in `tests/speech_text/mod.rs` with unit tests (`number_blind_normalisation`: regrouped phone
    number, digits against number words, misspelled number words, amounts, ordinals, and the words that only look like numbers);
    both CERs are reported by `speech_testset` and `speech_german`, the thresholds stay on the plain CER. Private scoring scripts and
    the harness for the December dictations and PolySchnack are outside the repository (`textverbesserung-2026-12/g7/` of nox's archive).
  - `DICTATE_SPEECH_PROMPT` for the measurement of part 2 (tests only); the numbers are in "Whisper command prompt" at the end of
    section 3, the decision is D12. The Parakeet limit for B3 PolySchnack is **≤ 5.0 %** for the fp32 encoder (Daniel, 20.12.2026; it was ≤ 6.5 % for int8 from 19.12.2026). The limit for int8 stays **≤ 6.5 %** (decided 19.12.2026; measured 8.04 %, a miss, known open gap).
  - Part 3 (the full 207 PolySchnack clips through dictate, both engines, on the state with G6): numbers in "Part 3: PolySchnack through dictate" (end of section 3). Whisper meets its limit, Parakeet int8 measured 8.04 % (a miss against its limit of 6.5 %, a known open gap), cause in the radio category; the fp32 encoder meets 5.0 % (4.92 %).

**Effort:** 6 blocks, 5 to 7 sessions including the two code reviews and one repair round.

## 8. Open measurements

| # | What | How | Needs |
|---|---|---|---|
| M1 | Which form Whisper large-v3-turbo and Parakeet v3 write for each command and number class (word, digit, mark, pause commas) | synthetic audio of the set (G5) through both engines | GPU, local TTS |
| M2 | PolySchnack German through dictate: raw engine CER and CER after the local stage; whether the benchmark's normalisation maps digits and number words | stored transcripts through the text harness (no GPU), then one run through dictate's pipeline | text harness; GPU for the full run |
| M3 | Current rate of a lost first word in the speech set | the `start` check over the logs of past `speech` runs, then live | none / GPU |
| M4 | Latency of the local stage before and after G1 and G3 | ignored test of B5 | none |
| M5 | CER and command item accuracy on Daniel's December dictations | after Daniel records them | recordings |
| M6 | Size, latency and accuracy of a small punctuation model | only if 5.3 says so | GPU/CPU run |
| M7 | Local TTS voices for AT and CH, and their licences | survey before G5 | none |

State 19.12.2026 (G5): M1 to M5 and M7 are closed with the results below; M2 is re-planned in one part (the full 207 clips through
dictate go to G7, reason in its result); M6 is not needed (5.3: no miss is an ambiguity error that no rule can express).

Results so far:

- **M4 after G3 (18.12.2026):** the B5 dictation now also holds three sentences with numbers, so G1's numbers are no
  baseline for it. Same text on blub, release build, 1,000 runs: G1 head `379eb38` p50 50 µs, p99 90–108 µs; G3 p50
  132 µs, p99 186–205 µs (two runs each). Under the 1 ms budget of B5. After the review fixes of PR #81: p50 133 µs,
  p99 189–230 µs (two runs).
- **M4 after G4 (18.12.2026):** same host, release build, 1,000 runs, other builds running on it. The G3 text (as in the
  lines below): p50 183–190 µs, p99 256–355 µs; with a G4 part (`ß`, a listed place, the Denglisch list) in DE, AT and CH:
  p50 190–200 µs, p99 245–392 µs (two runs). The spelling stage alone on 300 words: p50 40 µs, p99 64 µs. About 40 µs
  more than before G4 (p50 147 and 156 µs at the review of PR #84); under the 1 ms budget of B5.
- **M4 after the review fixes of PR #84 (18.12.2026):** the B5 dictation now holds three G2 sentences (quotes,
  brackets, gender form, slash, ellipsis), so it is no baseline for G2's numbers. Same text on blub, release build,
  1,000 runs: p50 147 and 156 µs, p99 191 and 284 µs (two runs). Under the 1 ms budget of B5.
- **M4 after G2 (18.12.2026):** same text on blub, release build, 1,000 runs, two runs: p50 141 µs, p99 256 and 261
  µs. Before G2 on the same tree (one run, the host was busy with another build): p50 135 µs, p99 278 µs. Under the
  1 ms budget of B5.
- **B2 after G3 (18.12.2026, private, local stage only, scoring of run 2):** G1 head 16.8 %, 18.1 %, 6 of 18 exact,
  number class 32 word errors. G3 in region DE (what the service fills until G4) and AT alike: 3.4 %, 3.8 %, 15 of
  18, number class 0. The 8 word errors left are `Klammer auf`/`zu` (G2), `Sankt` (G4) and the stage direction of the
  script.
- **B2 after the review fixes of PR #81 (18.12.2026, same scoring):** region DE 4.2 %, 4.5 %, 14 of 18, number class
  2: the Austrian mobile number stays one digit string in DE, because each region groups only its own prefixes (4.3).
  Region AT unchanged: 3.4 %, 3.8 %, 15 of 18, number class 0. With the region option (G4) AT users get the AT result.

- **M7, local voices (19.12.2026):** nothing was installed except the program Piper 1.8.0 (GPL-3.0-or-later; used as a tool, none
  of it enters the repo). Its index lists 11 German voices, all `de_DE`; there is no `de_AT` and no `de_CH` voice. Licences from
  the model cards: `thorsten` (data CC0; `medium` trained from a CC0 base voice, `high` from an English voice, not used),
  `thorsten_emotional` (CC0), `kerstin` (data CC0; `medium` trained from the Hi-Fi TTS voice 92, CC BY 4.0), `mls` (CC BY 4.0),
  `eva_k`, `karlsson`, `ramona` (M-AILABS; the card says "See URL", not checked, not used), `pavoque` (CC BY-NC-SA 4.0,
  excluded). Austria: `apptor-tiny-tts-at` v0.2 (Hugging Face, published 18.12.2026): speech and letter-to-sound models and code
  Apache-2.0, the Vocos sound filter MIT, accent trained on Austrian recordings of Mozilla Common Voice (CC0), two synthetic
  voices made with Qwen3-TTS (Apache-2.0), no real speaker; the accent is mild by the author's own account. Switzerland: no voice
  with a licence for this use was found (research systems exist, no released checkpoint). **Used:** `de_DE-thorsten-medium` for
  the DE rows, `de_DE-kerstin-medium` for the CH rows (so they test the Swiss forms of the stage, not Swiss pronunciation),
  `apptor-tiny-tts-at`, voice M2, accent 1.0, for the AT rows. Attribution: Thorsten-Voice (Thorsten Müller), the Kerstin
  dataset (OHF-Voice), Hi-Fi TTS (NVIDIA, CC BY 4.0), apptor (Apache-2.0). Models and the Python environment are in
  `/home/data/stt-test/g5-tts`, outside the repo; the audio stays out of the repo too.
- **M3, lost first word (19.12.2026):** first word of the reference against the first word of the text, in the logs of past
  speech runs: Whisper, 193 runs (baseline of 23.10., E1, T03, F5): 0 lost, 1 differs (t15, heard as "Ignorier" in one of three
  runs). Parakeet (E3 logs), 108 runs: 30 differ, all misheard words or English (t02, t08, t09, t15, t16, t05 once), none lost.
  Live at this head (`DICTATE_SPEECH_ALL=1`, 54 runs each): Whisper 0 differ, Parakeet 12 (t02, t09, t15, t16 in every run).
  Rate of a lost first word: 0 of 247 Whisper runs and 0 of 162 Parakeet runs.
- **M1, what the recognizers write (19.12.2026, 61 synthetic rows, up to 3 runs, Whisper q5_0 and Parakeet int8, step
  `speech`):**
  - **Spoken commands** (`Punkt`, `Komma`, `Fragezeichen`, `Ausrufezeichen`, `Doppelpunkt`, `Klammer auf`/`zu`,
    `Anführungszeichen`, `neue Zeile`, `neuer Absatz`, `Gedankenstrich`): both write the word, capitalised, with their own pause
    commas around it and a final period; neither turns the word into the mark. Exceptions: the recognizer sometimes writes
    the comma instead of the word `Komma` (Parakeet, rows m01 and m13), and it glues the command to the next word (`Zeilewelt`,
    `Zeilenwelt`, `DoppelpunktInnen`, `Ja-Anführungszeichen`, `Hallo-Ausrufezeichen`) or puts a comma inside it (`Klammer, auf`,
    `löscht, das letzte Wort`); `Beistrich` becomes `bei Strich` in both. In the December dictations Whisper wrote marks and no
    words for `Doppelpunkt`, `Ausrufezeichen` and a second `Komma` (M5).
  - **Numbers:** Whisper writes digits itself for amounts (`24,90 Euro`, `2400 Franken 50`), thousands (`25.000`), years
    (`2020`), times (`8.15 Uhr`), percent (`5%`), ordinal dates (`2. Jänner`) and counting (`1212`); phone numbers are digit
    strings with its own grouping (`0171 12 34 56`, `079 123 4567`, `06912345620`); `viertel neun` stays words. Parakeet writes
    number words (`vierundzwanzig Euro neunzig`, `fünfundzwanzigtausend`, `zwanzig zwanzig`) except ordinal dates (`2. Jänner`)
    and sometimes a digit before `Uhr`; phone numbers come as words with commas between the groups or glued (`fünfsechs`,
    `Frankenfünfzig`). So for Parakeet the number module of the stage makes the digits, for Whisper it mostly passes them on.
  - **Per class** (rows / `marks` ok / `start` ok / equal text, majority of the runs):

    | class | rows | Whisper marks | start | equal | Parakeet marks | start | equal |
    |---|---|---|---|---|---|---|---|
    | ambiguity | 6 | 6 | 6 | 6 | 6 | 6 | 6 |
    | denglisch | 4 | 4 | 4 | 1 | 4 | 4 | 1 |
    | edit | 3 | 3 | 3 | 3 | 2 | 3 | 2 |
    | gender | 3 | 3 | 3 | 1 | 0 | 3 | 0 |
    | layout | 3 | 2 | 3 | 2 | 1 | 3 | 1 |
    | number | 20 | 19 | 19 | 12 | 15 | 20 | 10 |
    | pause | 2 | 2 | 2 | 0 | 0 | 2 | 0 |
    | place | 5 | 4 | 5 | 3 | 1 | 4 | 1 |
    | punct | 7 | 6 | 6 | 3 | 4 | 7 | 2 |
    | quote | 1 | 1 | 1 | 0 | 1 | 1 | 1 |
    | region | 7 | 7 | 7 | 3 | 5 | 6 | 3 |
    | all | 61 | 57 | 59 | 34 | 39 | 59 | 27 |

    The 30 reproducible misses (6 Whisper, 24 Parakeet) are in `tests/speech/german-known-misses.tsv` with their cause. All but
    three are recognizer forms the stage does not read (G6); the three others are the recognizer mishearing a word. G6 removed
    13 of them (2 Whisper, 11 Parakeet; result in 7.3).
- **M2, PolySchnack (19.12.2026):** the data is on blub (207 clips, `stufe2/de/audio` of nox's archive, public data), and so are the
  transcripts of stage 2 (faster-whisper large-v3-turbo and Parakeet v3, other runtime, 205 German samples without the English
  interview). Local stage on the stored raw transcripts, CER of `tests/speech_testset.rs`, region DE and AT alike: **Whisper**
  6.37 % raw, 6.37 % after the stage, no sample changed. **Parakeet** 4.33 % raw, 4.88 % after (+0.55 points), 4 samples worse,
  none better. Three of the four are artefacts of the normalisation: a digit string that was spoken digit by digit (an order or
  serial number) is read as one cardinal, so `420875` counts as an error against `vier zwei null acht sieben fünf`, and an
  amount `243,50 €` loses the reference words `und` and `Cent`. One is a real stage defect and costs 4 characters (0.03
  points): `null eins, sieben, zwei, …` with commas between the digit words becomes `01, sieben, zwei, …`, half converted.
  Through dictate (Pulse, the whole chain), every third clip in file order (68 clips, 376 s; the full run is 20 minutes per
  engine in real time and does not fit the block): **Whisper** 6.78 % raw, 6.78 % after the stage (+0.00). **Parakeet int8**
  (what dictate ships) 5.86 % raw, 7.34 % after the stage (+1.49 points): the two clips that got worse are the same kind as
  above, a serial number and an order number spoken digit by digit and typed as digits (the stage output is right, the
  normalisation counts it as an error; without them the CER stays 5.86 %), so the stage did no real damage in these 68 clips.
  **Limits:** Whisper's provisional 9.0 % is confirmed (6.37 % and 6.78 %). Parakeet's provisional 5.0 % came from another
  runtime (fp32 on CUDA, 4.33 %); through dictate with int8 the raw CER is 5.86 %, so **≤ 6.5 %** (measured value plus margin)
  was the limit for Parakeet int8, decided by Daniel on 19.12.2026 (it stays in force for int8; the fp32 encoder has 5.0 % since 20.12.2026). The live figure after the stage (7.34 %) is above it, and
  5.86 % without the two artefact clips; the verdict was a miss until the normalisation is number-blind. G7 did that: the stage then adds
  0.00 points for both engines (stored and live), see "Re-measured with the number-blind CER" (end of section 3). The limit "the stage adds
  ≤ 0.1 points" holds for Whisper; for Parakeet it holds with the number-blind CER, the half-converted digit words stay a stage defect for
  G6 (they cost 4 characters, which the number-blind CER does not see). The full 207 clips through dictate were run in G7, part 3 (end of section 3).
- **M5, Daniel's December dictations (19.12.2026):** the 18 recordings (152.5 s) read in place through
  `private_set_over_pulse` (virtual Pulse source, own daemon, region DE pinned (the service on this machine resolves `auto` to AT since the time zone fallback is on, locale `en_US`, zone Vienna; the stage gives the same text in AT, see below), local
  stage on, no AI); the same raw text through the stage in region AT gives the same text for every sentence. CER of
  `tests/speech_testset.rs`, items as in the evaluation of 18.12. (39 command items and 13 number items, each checked by a pattern on the typed text):
  - **Whisper turbo, the installed `ggml-large-v3-turbo.bin`:** raw 10.99 %, after the stage 5.53 %; commands 36 of 39, numbers
    13 of 13: **49 of 52 = 94.2 %**; 7 of 18 sentences exact. The three missing commands are `Doppelpunkt`, `Ausrufezeichen`
    and the second `Komma` of one sentence: Whisper's own output holds a mark and no command word there, so the stage has
    nothing to read.
  - **Whisper q5_0 (the shipped default):** the same CER, 48 of 52 = 92.3 % (one number item more); 6 of 18 exact. The raw text
    differs from the other file in 1 of 18 sentences.
  - **Parakeet int8:** raw 14.25 %, after the stage 4.78 %; commands 35 of 39, numbers 9 of 13: **44 of 52 = 84.6 %**; 5 of 18
    exact. The four number misses are number words the recognizer misspells or splits (a date with an ordinal, an amount in
    thousands, a hyphenated document number, the phone number); the command misses are a lost `Ausrufezeichen`, a `Punkt`
    inside a domain name and one beside the digits of the phone number, and a `Strich` inside the document number.
  - **Normalisation artefact:** one phone number written as digits is read by the CER as a cardinal. With Whisper 59 of the 73
    character errors come from that sentence (it grouped the digits differently from the reference; the item check
    accepts that grouping). Without that sentence the CER is 1.11 % (Whisper) and 2.53 % (Parakeet); G7 fixes the normalisation.
  - **Against the bar:** Whisper misses the item target by 3 items (all recognizer losses) and the provisional 5 % by 0.53 points
    (artefact above); Parakeet meets the 5 % and misses the items by far (number words). Follow-ups: G6 (Parakeet number words
    are only partly in reach of a rule; the evaluation of 18.12. found that Parakeet fp32 reads them better, and the choice of
    engine is outside this plan) and G7 (Whisper prompt for the command words).
- **M4 and B5 at the end of G5 (19.12.2026):** the same ignored test, release build, 1,000 runs, two runs: G3 text p50 188 to 189
  µs, p99 252 and 297 µs; G4 text in DE p50 233 µs, p99 297 and 775 µs (max 1.49 ms in the first run, which started seconds
  after a build), AT p50 231 µs, p99 284 and 311 µs, CH p50 234 and 235 µs, p99 324 and 428 µs. Under the 1 ms budget of B5, the
  one slow run with 1.3 times margin.
- **B2 at the end of G5 (19.12.2026, private, local stage only, scoring of run 2):** region AT 1.3 %, 1.7 %, 17 of 18 exact; region
  DE 2.1 %, 2.4 %, 16 of 18 (2 number-class word errors: the Austrian mobile number stays one digit string in DE). Target met in
  both. The 3 word errors left in AT are the stage direction of the script.

## 9. Decisions for Daniel

State of 18.12.2026: D1 to D9 and D11 decided by Daniel; D10 decided by nox (follow-up outside this block).

Decided by Daniel on 19.12.2026 (after M2):

- **Limits of B3 PolySchnack:** Parakeet v3 int8 **≤ 6.5 %** (through dictate, raw 5.86 %), Whisper large-v3-turbo **≤ 9.0 %** (unchanged). **Added on 20.12.2026:** Parakeet with the fp32 encoder **≤ 5.0 %** (measured 4.92 %, met); the int8 limit is unchanged (measured 8.04 %, a miss, known open gap).
- **Whisper command prompt (G7 part 2):** measure only, do not switch on; the numbers go to the plan for Daniel to decide (D12). **D12, decided later the same day:** off by default, offered as a setting the user can switch on, with the neutral prompt P3 (section 3, "Whisper command prompt").

Set by the G7 spec (nox, 19.12.2026): the CER of the bar is the number-blind one (`words_blind`), the plain CER stays as a second column.

Decided by Daniel on 19.12.2026 (G6):

- **CH digits:** with region CH the recognizer's thousands groups take the apostrophe (`25.000` → `25'000`), only
  thousands groups; decimals, dates, times, versions, IP addresses, phone numbers and anything inside a word, path, URL or
  code stay (4.3).
- **A comma before a bracket or a dash** (m01, m13): the stage drops a comma directly before an opening bracket, a closing
  bracket or a dash in both cases, recognizer comma and spoken `Komma`, the same set the recognizer-comma rule covers. A
  comma directly before an opening bracket or a dash is almost never correct German, and the result should not depend on
  whether the recognizer wrote the word or the mark (rule `CommaBeforeBracket`; m01, m02 and m13 changed).
- **`auto` with region CH and recognizer digits:** the recognizer's digits stay as written also in region CH (no
  apostrophe; S8 holds); no code change (4.3).

Decided by nox on 19.12.2026 (G6): **`CommaBeforeBracket` also acts in English text.** A comma directly before a bracket or a dash is wrong there too, and the rule depends on the mark, not on the language (re-check N9).

Decided on 18.12.2026 with the start of G2 (all as proposed):

- **Euro in CH (D2 extended):** `EUR 24.90` in region CH, like `CHF 24.90` (G4; the G3 proposal of 4.3 is now fixed).
- **`drei Punkte` leaves the command table** (review of PR #84, B1; Daniel): it is ordinary text; `Auslassungspunkte` and `dot dot dot` stay (G2).
- **Austrian mobile numbers of 10 digits** stay accepted as older numbers (nox, review of PR #81; `MOBILE_AT`).

Decided by Daniel on 18.12.2026 (review of PR #79, block G1):

- **Command language on every engine (review B1):** the `language` setting (or a profile's own `language`) selects the
  voice commands with every model, also with Parakeet, which ignores it for recognition. The settings hint and the
  README say so. With the default `language = "de"`, English single words stay words (D1) also when Parakeet
  recognises English speech.
- **English scratch (review S6):** D7 covers only the German scratch phrases. English "scratch that" and "delete
  everything" count everywhere as before and discard everything dictated before them
  (`rules::ENGLISH_SCRATCH_GUARD = false`).

| # | Question | Proposal | State |
|---|---|---|---|
| D1 | English command phrases in German dictation | multi-word English phrases stay, single English words only in English dictation | **decided 17.12.:** English single words such as "comma" stay words in German dictation; English multi-word commands stay commands (G1) |
| D2 | Number style: words up to twelve in running text; thousands separator from five digits (always with currency); time `8:15` without `Uhr` (as in the December references) or `8:15 Uhr`; `€` after the amount; CH `CHF 1'200.50` with apostrophe; percent with a space | as written in 4.3 | **decided 17.12.:** as in 4.3; the time is `8:15` without `Uhr` (G3) |
| D3 | Group phone numbers after a known mobile prefix per region | yes, AT, DE and CH mobile prefixes only, otherwise one digit string | **decided 17.12.:** yes, after a known AT, DE or CH mobile prefix only; otherwise one digit string (G3) |
| D4 | Spoken gender forms (`:innen`, `*innen`, `_innen`); singular forms (`:in`) | plural forms as in 4.6, never generated; singular forms not supported (collide with the preposition `in`) | **decided 18.12.:** as proposed; `Doppelpunkt`, `Sternchen` and `Unterstrich` glue on both sides only before `innen`, which stays lowercase; never generated; no singular (G2, rows a14 to a16, a23, g01 to g08) |
| D5 | Source of the region | key in the dictation configuration, default from the system locale (`de_AT`, `de_CH`, otherwise DE) | **decided 18.12.:** as proposed; its own key in the dictation configuration, default from the system locale (G4). Done: `region`, values `DE`, `AT`, `CH` and the default `auto` (follows the locale; Daniel to confirm that the stored default is `auto`) |
| D6 | Next line after a comma and a break starts lowercase (letter style) | yes; changes one existing test | **decided 17.12.:** yes; `whisper_mark_before_paragraph_stays` changes with it (G1) |
| D7 | Scratch only at the end of a dictation or before a recognizer mark | yes (5.1) | **decided 17.12.:** scratch counts only at the end of a dictation or before a sentence mark of the recognizer; in the middle of a sentence it is text (G1) |
| D8 | Built-in Denglisch spelling list on by default in German | yes, user vocabulary wins | **decided 18.12.:** yes, on by default in German, the user vocabulary wins (G4). Done; no switch of its own |
| D9 | A "capitalise next word" editing command | not in this block | **decided 18.12.:** not in this block |
| D10 | Whether the AI prompts must also keep AT and CH words and spellings | follow-up for the AI tool, not part of this block | **decided 18.12. (nox):** a follow-up for the AI tool, not part of the German blocks |
| D11 | Numbers tied to `voice_commands` (review of PR #81, S9) | own switch | **decided 18.12.:** numbers are formatted also with voice commands off, with their own switch `features.format_numbers`, on by default, on the settings page next to the voice commands (G3) |
| D12 | Switch a Whisper `initial_prompt` with the command words on by default (G7 part 2) | Measured, numbers at the end of section 3: P2 and P3 lift the December items (98.1 to 100 % and 96.2 %, off 90.4 %) and bring back the command words Whisper writes as marks, but a prompt changes the first word in sentence 17 of the December dictations and in two sentences of the speech set (`t15`, `t16`; bar B4); P1 (word list) is worse. One speaker, 18 dictations | **decided by Daniel 19.12.:** the prompt stays **off by default** and is offered as a **setting the user can switch on**, with the neutral prompt **P3** (it shares no phrase with the December dictations). **Done (20.12.2026):** config key `command_prompt` (top level, next to `initial_prompt`, default `false`, so a file without it stays off), Settings › Recognition › Quality › "German command words as a hint", README. `dictate_finish::vocabulary::COMMAND_PROMPT` is P3, put in front of `initial_prompt` and the vocabulary terms (those keep their own 200 characters); it applies only to German dictation (also a profile's language) and only to Whisper, Parakeet's capabilities drop every prompt |
