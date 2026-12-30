# code-gauge

[![npm version](https://img.shields.io/npm/v/code-gauge.svg)](https://www.npmjs.com/package/code-gauge)
[![license](https://img.shields.io/npm/l/code-gauge.svg)](https://www.npmjs.com/package/code-gauge)
[![Test](https://github.com/WillBooster/code-gauge/actions/workflows/test.yml/badge.svg)](https://github.com/WillBooster/code-gauge/actions/workflows/test.yml)
[![Test rust](https://github.com/WillBooster/code-gauge/actions/workflows/test-rust.yml/badge.svg)](https://github.com/WillBooster/code-gauge/actions/workflows/test-rust.yml)
[![semantic-release](https://img.shields.io/badge/%20%20%F0%9F%93%A6%F0%9F%9A%80-semantic--release-e10079.svg)](https://github.com/semantic-release/semantic-release)
[![wbfy](https://img.shields.io/badge/wbfy-22.16.1-1e90ff.svg)](https://github.com/WillBooster/shared/tree/main/packages/wbfy)

A command-line tool that ranks the files of a project by refactoring priority and checks code
against metric thresholds, built for AI-agent workflows: an agent asked to "refactor this
repository" runs `code-gauge` and starts from the top of the list, `code-gauge check` lists every
function, file, and duplicated block over a threshold, and a PR pipeline runs
`code-gauge check --base main` to make the agent fix the violations in the code its change touches.
Measurement uses tree-sitter, and the output is deliberately small — only the metrics that tell an
agent _what to change_ are measured and reported, so nothing in the output anchors an agent toward
out-of-scope "improvements". A [programmatic API](#programmatic-api) is also available.

## Getting started

```sh
# Run without installing
npx code-gauge path/to/project

# Or install globally
npm install -g code-gauge
code-gauge path/to/project
```

The CLI scans JavaScript, JSX, TypeScript, TSX, Python 3, Go, Rust, Java, Kotlin, C#, Ruby, C, and
C++ files. By default it skips generated, vendor, test, and tool directories (including
`.cloudflare` and `.wrangler`) as well as
[generated and excluded files](#excluded-files), and prints the top 10 refactoring candidates:

```
Measured 123 files under /path/to/project (code LOC 45678, NCSS 23456, functions 1789)

Refactoring candidates (top 10 of 123):
1. src/metrics.ts (score 2.87): worst function TreeMeasurer.measure (L120-310) cognitive 42, NCSS 220, nesting 6; duplicated lines 180 (20%, shared with src/other.ts); file NCSS 1240
...
```

## Ranking model

Every file gets a score that is the sum of its repository-relative percentile ranks (each in `[0, 1)`)
over three dimensions:

- **Worst-function cognitive complexity** — the SonarSource cognitive-complexity model, the
  measure of understanding effort with the strongest empirical support among structural metrics.
- **Duplicated lines** — distinct lines covered by within-file duplicate blocks or cross-file
  duplicate occurrences (Type-1/2 clones, gapped and near-miss Type-3 clones).
- **File NCSS** — non-commenting source statements, a comment- and formatting-independent size
  measure calibrated against PMD's `NcssCount`.

Ranking is relative to the scanned project and ignores the
[thresholds](#threshold-check-code-gauge-check): the top of the list is worth refactoring first
regardless of where any cutoff would sit. Each reported file carries
the concrete evidence (worst function with location, duplication with partner files, file size) so
an agent can act on it directly. A method is named with the type or module it belongs to
(`TreeMeasurer.measure`), as in the threshold check.

### Finding code to consolidate

```sh
code-gauge rank --duplicates src
code-gauge rank --duplicates --duplication-min-tokens 80 --top 5 --json src
```

`--duplicates` ranks groups of matching blocks within and across files together. A group with
three 12-line copies scores 24 redundant lines. The score counts each matched line once per file
in the group, then subtracts the largest copy's matched line count. Groups scoring zero are omitted.
Raising the minimum token count focuses the search on larger blocks.

The ranking omits a within-file group when one cross-file group already shows each local copy
at a distinct location. The ranges must match exactly or share a majority of the local copy's
matched lines with at most two of those lines missing. This keeps longer local matches visible
when only a fragment repeats across files.

Use the score to decide which copies to compare. Groups can overlap, and similar code can serve
different purposes. To track duplication across edits, compare the reported total of distinct
duplicated lines across the entire scan, including all copies, with the same detection settings.

Text lists up to five locations per group. JSON includes every location in each reported group.
It reports `summary.duplicatedLineCount`, `totalRankedGroups`, `truncated`, and `groups`. Each group
has `redundantLines` and `occurrences` with `file`, `startLine`, `endLine`, `matchedLines`, and
`functionName` when a named function spans those lines. The narrowest such function supplies the name.

### Finding complex decisions

```sh
code-gauge rank --functions --top 20 src
```

This view alternates between two lists of functions, highest cognitive complexity first and most
decision points first. It breaks ties by NCSS, skips repeats and stops at `--top`. This surfaces
flat conditions alongside nested control flow. Each entry shows the largest cognitive blocks
and the reasons in applicable allowance comments. JSON calls these fields `largestBlocks` and
`allowances` in `functions`. Use either `--functions` or `--duplicates` for one ranking.

## Comparing changes

```sh
code-gauge diff --base main
code-gauge diff --base HEAD --json --top 20 src
```

`diff` compares the merge base of the given ref and HEAD with the working tree, including staged,
unstaged and untracked Git-visible files. It reads Git objects without checking out another revision.
Run it inside the checkout to compare. The target is a path within that checkout, relative to the
current directory or absolute. It selects that path and its descendants in each revision.
Use the checkout's own path. When a directory is deleted, replaced by a file or turned into a link,
name that directory directly. A target below it has no real parent in the checkout.
An explicit path below the root must contain measurable source on at least one side.
Selected Git paths must be valid UTF-8. Use the exact Git spelling for targets and
exclusion patterns. On macOS with
`core.precomposeUnicode` enabled, `diff` requires precomposed (NFC) names. It stops if a
selected path stored in the index or base tree has an incompatible spelling. Compare those
paths in a checkout that preserves their spelling. The comparison also stops if multiple
selected source paths resolve to one file.
Both sides use the working tree's configuration, Git attributes and exclusion rules.
Production and tests are always measured separately, including their
within-group duplication with unchanged files in the target. An incomplete scan fails the command.
Inside a checkout, use the destination's Git path to compare the contents of a symbolic link.
Replacing a tracked file or directory with a link counts as removing its original contents.

The JSON sections `production` and `tests` give `before`, `after` and `delta` (after minus before).
Decision points sum each function's cyclomatic complexity minus one. They include short-circuit
operators and exclude top-level code outside functions. Extracting a helper adds no decision
point by itself. Compare these totals with NCSS and the largest cognitive complexity to spot
changes that only spread branching over more functions.

The `fileChanges` list reports each file's metric deltas, including changes in duplication
in an untouched file. `changes` lists function additions, removals and changes in NCSS,
decision points or cognitive complexity. Both lists are ordered by absolute NCSS change.
`--top` limits each list, leaving `totalChangedFiles`, `totalChangedFunctions`
and the totals intact. Function matching uses unique qualified names within a path, following Git's
detected file renames. A renamed function appears as a removal and an addition. Anonymous and
ambiguous names contribute to totals only. Nested bodies can contribute to their parent's NCSS,
so summing individual changes can double-count statements.

## Options

The ranking command (`code-gauge [target]`, or spelled out, `code-gauge rank [target]`) accepts:

| Option                                     | Description                                                                     |
| ------------------------------------------ | ------------------------------------------------------------------------------- |
| `--config <path>`                          | Use this config file instead of the auto-detected `code-gauge.config.json`.     |
| `--top <n>`                                | Number of candidates to report (default: 10).                                   |
| `--functions`                              | Rank functions by cognitive complexity and decision points.                     |
| `--duplicates`                             | Rank duplicate groups by redundant lines.                                       |
| `--include-tests`                          | Include test files and test directories.                                        |
| `--json`                                   | Print machine-readable JSON.                                                    |
| `--fail-on-error`                          | Exit with code 1 when any file or directory cannot be scanned.                  |
| `--duplication-min-tokens <n>`             | Minimum normalized token count for a duplicate region (default 40).             |
| `--duplication-max-gap-tokens <n>`         | Maximum token gap merged into one gapped clone group; 0 disables (default 30).  |
| `--duplication-min-similarity-percent <n>` | Minimum similarity percent for near-miss clones; 100 = exact only (default 70). |

## Threshold check (`code-gauge check`)

```sh
code-gauge check                     # every violation in the current directory
code-gauge check --base main         # only violations in what the working tree changed since main
code-gauge check --base main src/api # the same, for the changed files under src/api
```

`code-gauge check [target]` reports every violation of the thresholds below, as a warning or as an
error, in the files under
the target. Inside a git repository it measures the repository's git-visible files (tracked, or
untracked and not ignored), so a block copied from a file outside the target is reported with that
file as its partner, and a copy that exists only in a git-ignored file is not duplication. The
built-in skipped directory names (`vendor`, `fixtures`, test directories, ...) apply below the
target, as in the ranking command, so `code-gauge check vendor` checks what is in `vendor`. A
git-ignored file is checked only when it is the target itself, and a directory git ignores (itself or
through a parent directory) is an error as the target (exit code 2). A directory git does not
ignore passes as a check of zero files when it holds no git-visible source file, for example when
its only sources are ignored build output. What git cannot list, such as an untracked directory it
cannot open, is not git-visible; git's warning about it is passed on as a warning of the check.
Outside a git repository it walks the target directory
like the ranking command. The thresholds:

| Rule (metric)                  | Violation                                                           | `warn` | `error` |
| ------------------------------ | ------------------------------------------------------------------- | ------ | ------- |
| `functionCognitiveComplexity`  | a function's cognitive complexity is above it                       | 15     | 30      |
| `functionCyclomaticComplexity` | a function's cyclomatic complexity is above it                      | off    | off     |
| `functionNcss`                 | a function's NCSS is above it                                       | 30     | 60      |
| `functionNestingDepth`         | a function's nesting depth is above it                              | off    | off     |
| `functionParameterCount`       | a function's parameter count is above it                            | 6      | off     |
| `functionHalsteadVolume`       | a function's Halstead volume is above it                            | off    | off     |
| `functionHalsteadDifficulty`   | a function's Halstead difficulty is above it                        | off    | off     |
| `functionHalsteadEffort`       | a function's Halstead effort is above it                            | off    | off     |
| `functionDepDegree`            | a function's DepDegree is above it                                  | off    | off     |
| `fileNcss`                     | a file's NCSS is above it                                           | 400    | 1000    |
| `duplicateLines`               | a duplicated block holds at least this many lines matched in a copy | 15     | off     |
| `testNcssPercent`              | the target's test NCSS, as a percentage of its other NCSS, is above | 30     | off     |

`testNcssPercent` holds the test code of the checked directory in proportion to its production
code: the NCSS of its test files against that of the other files the check measures. A file counts
when the check would take it with tests included, judged by its path below the target as the scan
judges it (so `check vendor` counts the tests in `vendor`), and is a test by its whole repository
path: a test directory name in any of its directories, or a test file name as its file name (so a
targeted test directory holds only tests, while a directory named like a test file does not make
its files tests). A
test file that cannot be read leaves the check incomplete, like a file the check covers, and no share is reported while any file under the target is unmeasured. It is one
violation of the whole directory, of kind `project`, and none when the target is a file, the
directory holds no production code, or the check runs outside a git repository, where there is no
root to tell test directories by, or in a sparse checkout, which leaves part of the project out (a
warning says so). With `--base`, it is reported only when the share exceeds its limit and the
change touches a test: git lists a path as changed since the merge-base or untracked, and the
check's files still include it under the target as a test by its name. A change that
touches no test, or only deletes or moves tests out, is never blamed for a share it did not raise;
one that does is told to keep a test it adds only when the project's test rule (the project's own
criteria for when a test is worth having) justifies it, and to delete or merge the others. Without
`--base`, a violation states how much test NCSS is above the strictest active limit and asks to review the tests
against the project's test rule and delete or merge those it does not justify.
No directive allows it, and no override can change
its limit: `"testNcssPercent": "off"` in the config's `rules`, or `--warn testNcssPercent=off
--error testNcssPercent=off` on the command line, disables it at both levels.

Every threshold has a limit per level, and a value is reported at the most severe level whose limit
it violates. The warning limits mark code worth simplifying when it is touched; the error limits
mark code to fix, and only errors fail the check (exit code 1).

The defaults, except that of `testNcssPercent`, come from the 45,123 functions the WillBooster organization wrote in its repositories
(of 153,771 measured; copies of third-party projects and course material are left out), and from
ratings of 225 of those functions, 47 of their files, and 60 of their duplicated blocks: a warning limit sits where most rated items were worth changing or borderline, an error
limit where nearly all were worth changing. Cognitive complexity above 15 flags 3.1% of the
functions and above 30 flags 1.0%; NCSS above 30 flags 2.6% and above 60 flags 0.6%. Of the
thresholds that are off, nesting depth flags no function that cognitive complexity misses, and
cyclomatic complexity and Halstead difficulty flag functions rated like unflagged ones; Halstead
volume, Halstead effort, and DepDegree are high mostly where a function is long or takes many
parameters, which the limits above already flag.
The `testNcssPercent` default is a warning just below the median test share in NCSS (31.6%) of 62
checkouts of the organization's repositories on one developer's machine, and no error: no ratings back it, so it asks for a review of the tests
rather than marking code to fix.
[How the default thresholds were calibrated](docs/threshold-calibration.md) holds the corpus, the
distributions per language, the ratings, and the reasoning per threshold.

Cognitive complexity, NCSS, Halstead volume, and DepDegree of a function cover the functions nested
in it, so a limit of these that a function and a function nested in it both violate is reported
for the outer function only. The other limits measure a function's own body (or, for Halstead
difficulty and effort, a ratio that can be higher for the nested function alone) and are reported
for each function.

A duplicated block is one occurrence of a within-file or cross-file clone, found with the
[duplication detection settings](#duplication-detection-settings); its span runs from its first to
its last line, and its length is the number of lines of that span matched in another copy. Lines
that are blank or comment-only do not count, so that a copy has the same length whether or not it
is commented, and neither do the lines the copies do not share: those between the matched parts of
an edited copy, and those a block that resembles another as a whole (a near-miss clone, at least
`minSimilarityPercent` similar) adds or rewrites. A line of such a block counts when its copies
match more than half of the line's tokens between them, or when a part of the block matched exactly reaches it. Occurrences of at least the warning or the error
`duplicateLines` limit that overlap in a file are reported as one block covering all of them, at the
level its duplicated lines reach, each line counted once; copies of each other that merely share a
line (the branches of an `else if` chain) are reported as blocks of their own.

Each limit is set by its metric in the config's [`rules`](#configuration), for the files matching
glob patterns in its `overrides`, or with `--warn <metric>=<limit>` and `--error <metric>=<limit>`
on the command line (repeatable, e.g. `--warn functionNcss=80 --error duplicateLines=off`), where
`off` disables the limit. The command line wins over the whole config file, overrides included.

With `--base <ref>`, the check covers only what the working tree changed since the merge-base of
`<ref>` and `HEAD` (committed, staged, unstaged, and untracked changes; nothing is checked out):

- a function, when a diff hunk touches its span; deleting lines inside the span counts, and so does
  deleting lines after the last line of a Python function (blank and comment-only lines aside), which may have been its
  tail;
- a file-level threshold, when the change adds or deletes lines of the file (a rename or a mode
  change alone does not count);
- a duplicated block, when it overlaps lines the change added;
- the whole file, when the change touches a [directive](#allowing-a-warning-in-the-code): it edits
  a directive's line or the lines between it and its function (through the next code line for a
  directive attached to no function), or deletes a line holding one. Editing the function itself
  only touches the function;
- the share of test code (`testNcssPercent`), when the change touches a test. The share counts
  every file under the target, so a file there that cannot be measured, changed or not, leaves the
  check incomplete.

`--base` filters the report: the working-tree files the scan measures and the duplication found
are those of the check without it, so code pasted from an unchanged file is reported where it was
pasted. The test files the scan skips are measured for the share only when the change touches a
test, so only then can one of them that cannot be read leave the check incomplete. A
violation the change did not introduce is reported too once the change touches its function, file,
or duplicated block. `--base` requires a git repository.

`check` prints a header, the first of these that applies:

1. `Check could not complete`: a file the check covers could not be measured.
2. `No threshold violations`: nothing violates a threshold and no
   [directive](#allowing-a-warning-in-the-code) has an error.
3. `Directive errors`: nothing violates a threshold, but directives have errors.
4. `Threshold violations`: otherwise.

The header is followed by one line per violation and directive error, the errors first, each level
ordered by path and line, and then one remediation hint per violated metric:

```
Threshold violations: 1 errors, 2 warnings (1 functions, 0 files, 2 duplicated blocks) (4 files, 5 functions checked).
error: src/legacy.ts:1-48 Rules.decide: cognitive complexity 34 (max 30; largest parts L12-31 19, L33-40 isLegacy 8, L44 2), NCSS 36 (warning max 30)
warning: src/report.ts:1-18: duplicated lines 18 (max 14), also at src/summary.ts:1-18
warning: src/summary.ts:1-18: duplicated lines 18 (max 14), also at src/report.ts:1-18

How to fix:
- cognitive complexity: flatten nested branching with early returns and extract nested blocks into named functions.
- NCSS: move each group of statements that forms one step into a named function.
- duplicated lines: extract the repeated code into one shared function or module and call it from every location.
```

A violation's level is that of its most severe limit. A function gets one line listing every
threshold it exceeds, each with the largest value its violated limit allows and, when that limit is
milder than the line's level, the limit's own level; a method is named with the type or
module it belongs to (`Rules.decide`), as is a function written as the value of a field or of a
constant of a namespace, and a member of a JavaScript or TypeScript object literal with the path
the object is bound to (`api.load` for `const api = { load() {} }`). When `cognitiveBlocks` is non-empty, a cognitive-complexity violation also names up to three parts of the function
adding the most to it (largest first), each with its lines, its name when it is a nested function,
and what it adds: the outermost branching constructs and nested functions of the body or, where one
of them merely wraps most of the function (a loop or an unnamed callback around the whole body),
the ones inside it (see [Metrics](#metrics) for when `cognitiveBlocks` is empty). A file-level violation prints the path without a line span, and a duplicated block lists
up to three of its other copies, the largest first.
Paths are relative to the repository root, or to the target directory outside a git repository.

| Exit code | Meaning                                                                                                                          |
| --------- | -------------------------------------------------------------------------------------------------------------------------------- |
| 0         | No errors; warnings do not fail the check.                                                                                       |
| 1         | Errors: an error-level violation or a directive problem.                                                                         |
| 2         | The check is incomplete: a file it covers could not be measured, or the arguments, config file, target, or base ref are invalid. |

A file that cannot be measured causes exit code 2 only when the check covers it: a file under the
target or, with `--base`, a changed file under the target. While `testNcssPercent` applies, every
file under the target counts, changed or not, since the share counts all of them, and a path git
lists but cannot reach counts as unmeasured rather than deleted. Other unmeasured files of the repository are warnings on stderr.

`check` accepts `--config`, `--include-tests`, `--json`, and the `--duplication-*` options of the
ranking command.

### Allowing a warning in the code

When code exceeding a warning limit is deliberately kept, a comment on a line of its own allows the
warnings of a metric, with the reason:

```ts
// code-gauge-allow functionParameterCount -- mirrors the positional API of the vendor SDK
export function createClient(host, port, user, password, database, timeout, retries, logger) {
```

```py
# code-gauge-allow-file functionParameterCount -- each benchmark passes its whole setup
```

- `code-gauge-allow <metric> -- <reason>` covers the function starting on the next code
  line, the functions nested in it, and the duplicated blocks starting in it. Only comment lines
  may stand between the directive and that line. Where a function's span starts below its
  decorators or attributes (Python and Rust), the directive goes below them; where the span
  includes them (Java, Kotlin, C#, and TypeScript), above them. A directive after code on the same line is
  not read.
- `code-gauge-allow-file <metric> -- <reason>` covers the whole file, and is the only way to
  allow `fileNcss`.
- `<metric>` is a metric name of a function, file, or duplication violation in the
  [JSON report](#json-report) (`functionCognitiveComplexity`, `duplicateLines`, ...), and the reason
  is required. `testNcssPercent` is not one: a directive naming it is an error, and the share of
  test code is kept or turned off only by its limit: `"off"` in the [config](#configuration)'s
  `rules`, or `--warn testNcssPercent=off --error testNcssPercent=off` on the command line.

A directive allows warnings only: a value above an error limit is reported as usual, and is fixed
or its limit changed in the [config](#configuration). A copy of a duplicated block is reported in
its own place, so each copy needs a directive of its own. The report counts the limits directives
allowed, and lists as errors each directive that is malformed or misplaced, or whose metric exceeds
no limit in the code it covers; with `--base`, only those whose line or covered code the change
touches.

### JSON report

`code-gauge check --json` prints:

```json
{
  "passed": false,
  "base": "main",
  "mergeBase": "9f624517156db3290e189b9fd0b8ed38de39a04c",
  "summary": {
    "violationCount": 2,
    "errorViolationCount": 1,
    "warningViolationCount": 1,
    "functionViolationCount": 1,
    "fileViolationCount": 0,
    "duplicationViolationCount": 1,
    "projectViolationCount": 0,
    "checkedFileCount": 2,
    "checkedFunctionCount": 2,
    "allowedLimitCount": 0
  },
  "violations": [
    {
      "kind": "function",
      "level": "error",
      "file": "src/legacy.ts",
      "startLine": 1,
      "endLine": 48,
      "exceeded": [
        {
          "metric": "functionCognitiveComplexity",
          "label": "cognitive complexity",
          "value": 34,
          "level": "error",
          "limit": 30
        },
        { "metric": "functionNcss", "label": "NCSS", "value": 36, "level": "warning", "limit": 30 }
      ],
      "name": "Rules.decide",
      "largestBlocks": [
        { "startLine": 12, "endLine": 31, "cognitiveComplexity": 19 },
        { "startLine": 33, "endLine": 40, "cognitiveComplexity": 8, "name": "isLegacy" },
        { "startLine": 44, "endLine": 44, "cognitiveComplexity": 2 }
      ]
    },
    {
      "kind": "duplication",
      "level": "warning",
      "file": "src/pasted.ts",
      "startLine": 1,
      "endLine": 18,
      "exceeded": [
        {
          "metric": "duplicateLines",
          "label": "duplicated lines",
          "value": 18,
          "level": "warning",
          "limit": 15
        }
      ],
      "partners": [{ "file": "src/report.ts", "startLine": 1, "endLine": 18 }]
    }
  ],
  "directiveProblems": [],
  "errors": [],
  "warnings": []
}
```

- `passed`: `true` when no violation is an error, no directive has a problem, and every covered
  file was measured (exit code 0).
- `base`, `mergeBase`: the `--base` ref and the commit compared against; absent without `--base`.
- `summary`: the violation counts in total, per level, and per kind, and the number of files and
  functions checked for code violations: those under the target or, with `--base`, the changed
  files under it and the functions the change touches (the text report's header counts the same;
  neither counts the test files only the share of test code measures), and `allowedLimitCount`, the exceeded limits that
  [directives](#allowing-a-warning-in-the-code) allowed, which `violations` leaves out.
- `violations`: the errors first, each level ordered by `file`, then `startLine`; a violation of
  kind `project` comes first within its level. Each has
  - `kind`: `function`, `file`, `duplication`, or `project`;
  - `level`: `error` when any of its `exceeded` limits is an error, otherwise `warning`;
  - `file`, `startLine`, `endLine`: the 1-based line span of the function or duplicated block; for
    kind `file`, the first and last line of the file; for kind `project`, only `file`, the checked
    directory relative to the repository root (`.` for the root);
  - `testNcss`, `productionNcss`, and `excessTestNcss`: only for kind `project`; the NCSS of the
    test files and of the other files, and the test NCSS above the strictest active limit (which
    can exceed what is above the limit of the level reported);
  - `name`: only for kind `function`; a member's name follows the type, module, or object it
    belongs to (`Rules.decide`), and a function without a name is `<anonymous>`;
  - `exceeded`: every violated threshold with its `metric` (the rule's name in the config and on
    the command line, e.g. `functionNcss`), the `label` the text report prints
    for it, the measured `value`, the most severe
    `level` whose limit the value violates, and that `limit`. A value violates when it is above the
    limit; `duplicateLines`, the lines of the block matched in another copy, violates from the limit on;
  - `largestBlocks`: only for a function exceeding a cognitive-complexity limit that has non-empty
    `cognitiveBlocks` (see [Metrics](#metrics)); the parts the
    text report names, each with its line span, the `cognitiveComplexity` it adds to the function,
    and its `name` when it is a named nested function;
  - `partners`: only for kind `duplication`; every other copy of the block, largest first. A
    place repeating only a part of the block (less than `minSimilarityPercent` of its tokens) is
    not a copy of it, and is listed only for a block that no place copies as a whole, its parts
    being repeated in different places.
- `directiveProblems`: the directives the text report lists as errors, each with its `file`,
  `line`, and `message`, ordered by `file`, then `line`.
- `errors`: the files the check covers that could not be measured (exit code 2); unrelated to the
  `error` level of a violation.
- `warnings`: files measured without cross-file duplication data, unmeasured files of the
  repository the check does not cover, what git warned while listing the files (passed on as it
  printed it), and that the test share is not measured in a sparse checkout.

## Configuration

`code-gauge` looks for `code-gauge.config.json` by walking up from the target directory.
For `diff`, the search starts at the target if it is a real directory and at its parent otherwise.
Use `--config` to select a specific configuration.
Automatic discovery can continue above the checkout. When you pass `--config` to `diff`,
a file with exclusion patterns must be in the search directory or one of its ancestors
inside the checkout. Use that directory's direct Git path. For example,
put a shared preset at the checkout root and exclude `src/bindings/**` relative to
that root. A config without exclusion patterns can be anywhere.
The following config reproduces every built-in default:

```json
{
  "$schema": "./node_modules/code-gauge/schema.json",
  "duplication": {
    "minTokens": 40,
    "maxGapTokens": 30,
    "minSimilarityPercent": 70
  },
  "rank": { "top": 10 },
  "rules": {
    "functionCognitiveComplexity": { "warn": 15, "error": 30 },
    "functionCyclomaticComplexity": "off",
    "functionNcss": { "warn": 30, "error": 60 },
    "functionNestingDepth": "off",
    "functionParameterCount": { "warn": 6, "error": "off" },
    "functionHalsteadVolume": "off",
    "functionHalsteadDifficulty": "off",
    "functionHalsteadEffort": "off",
    "functionDepDegree": "off",
    "fileNcss": { "warn": 400, "error": 1000 },
    "duplicateLines": { "warn": 15, "error": "off" },
    "testNcssPercent": { "warn": 30, "error": "off" }
  },
  "overrides": [],
  "exclude": [],
  "includeTests": false,
  "failOnError": false
}
```

The command line wins over the config file, which wins over the defaults. Unknown settings are
rejected so stale configuration fails loudly. `rank.top` and `failOnError` apply to the ranking
command only. `$schema` points editors to the JSON Schema the package ships at
`node_modules/code-gauge/schema.json`, generated from the CLI's own validation, for completion and
checking as you type. The path is relative to the config file, so the example assumes code-gauge is
installed as a dependency in the config's directory; a config elsewhere names the path to that
`node_modules` (`../../node_modules/code-gauge/schema.json`), and `$schema` can be left out, since
the CLI validates the file either way.

`rules` maps a [metric](#threshold-check-code-gauge-check) to `"off"`, which disables it at both
levels, or to an object with a `warn` and an `error` limit, each a non-negative number or `"off"`.
A metric or a level that no rule or override sets keeps its default, and `0` is a limit like any other number.
Nothing else turns a limit off: `null`, `false`, and other values are rejected.

`overrides` sets rules for the files matching any of its `files` glob patterns, relative to the
config file's directory and matched against a file's real path: a file reached through a symbolic
link is matched by the link's target, even where a violation prints the link's path. A pattern
reaches outside that directory only when it starts with `..` after any leading `./` (`../src/**`,
`./../src/**`), so a brace pattern
mixing a parent and a local alternative is written as two patterns. Patterns follow Node's glob
matching, where `*` and `**` skip names starting with a dot, so a measured directory such as
`.github` is named explicitly (`.github/**/*.py`). As in ESLint's flat config, each matching entry changes only the levels it
sets, later entries winning: an override with `{ "error": 100 }` keeps the `warn` limit set by
`rules` or an earlier entry, and `"off"` sets both levels off. `testNcssPercent` is measured for the whole checked directory, so it cannot be set in an
override:

```json
{
  "rules": {
    "functionNcss": { "warn": 30 },
    "functionParameterCount": { "warn": 5 }
  },
  "overrides": [
    { "files": ["**/*.tsx"], "rules": { "functionNcss": { "warn": 50 } } },
    { "files": ["scripts/**", "**/*.py"], "rules": { "functionParameterCount": "off" } }
  ]
}
```

### Excluded files

Every command skips, besides the built-in directories and file names:

- files matching an `exclude` glob pattern (e.g. `"exclude": ["src/legacy/**", "**/*.pb.ts"]`),
  relative to the config file's directory and matched with Node's `path.posix.matchesGlob` (forward slashes on every platform);
- files git attributes mark `linguist-generated` or `linguist-vendored` (the attributes GitHub
  uses to collapse generated diffs, e.g. `src/api/** linguist-generated` in `.gitattributes`);
- files with a generated-code marker in their first 5 lines: an `@generated` tag or a line
  mentioning "generated" followed by "do not edit" / "do not modify" (e.g. Go's
  `// Code generated by <tool>. DO NOT EDIT.`). Mark a hand-written file `-linguist-generated` to
  keep it measured despite such a line.

Naming a supported file directly bypasses these exclusions. In a Git repository,
[`check`](#threshold-check-code-gauge-check) skips Git-ignored files unless named directly.
[`diff`](#comparing-changes) always selects files from the merge-base tree and the Git-visible
working tree. An ignored, untracked file stays out of the comparison even when named directly.

### Duplication detection settings

The `duplication` section tunes how clones are detected:

- `minTokens` (default 40): minimum normalized token count for a region to count as a duplicate.
  Raise it to report only substantial copies; lower it to catch small ones.
- `maxGapTokens` (default 30): copies edited in one spot split into two exact matches around the
  edit; adjacent matches separated by at most this many tokens are merged back into a single gapped
  (Type-3) clone group. `0` disables merging. Applies to within-file detection and to cross-file
  matching alike.
- `minSimilarityPercent` (default 70): blocks the exact pipeline misses are additionally compared by
  similarity (n-gram filtration, then token-level longest-common-subsequence verification, following
  NIL and NiCad), so a near-miss (Type-3) clone with scattered small edits is still reported when
  both blocks are at least this similar and share more than half of their content-bearing tokens
  (names and literal values, weighted by rarity so ubiquitous names count less, after ECScan). Two
  refinements apply the same threshold: blocks whose top-level statements were reordered are also
  compared in a canonical statement order, and a copy embedded in added code (on one side or both)
  is matched on its cores, provided the two blocks are within 3 times each other's length (a
  threshold below 34% widens this to whatever the threshold allows): the chain of n-grams unique to
  both blocks (only those continuing a diagonal run) is split at gaps of more than 30 tokens, each
  segment must pass the same threshold on its own, and the verified cores, not the whole blocks,
  are reported. A block that holds a clone already reported is compared too, so an edited copy is
  listed with the identical copies beside it and counts what it shares with them, and two blocks
  alike as wholes are listed as such even when a part of them matches exactly.
  `100` disables near-miss detection. Applies to within-file detection and to cross-file matching alike; across files,
  n-grams shared by more than 1000 blocks (syntax boilerplate) are left out of the filtration index
  so boilerplate cannot make candidate counting quadratic in the block count.

## Metrics

For C, C++, and C# files merged across preprocessor configurations (files with an unterminated `#if` or a top-level `#elif` fall back to physical measurement), complexity describes the file as written. The code of every arm of a conditional directive counts, except an arm that no preprocessor configuration allowed by the supplied source compiles, which counts like a comment. Inside a function body, a conditional group of which configurations compile at least two arms (a group without `#else` has an empty one) counts like the control flow it expresses: `#if`, `#ifdef`, and `#ifndef` like `if`, `#elif` like `else if`, and `#else` like `else`, in cyclomatic and cognitive complexity and nesting depth, with the logical operators of each condition counted as written; code inside an arm is one level deeper. Groups outside function bodies add nothing. A function is identified by its name position and closing boundary in the file: definitions in different arms are separate functions, alternative headers that share a closing boundary (or split bodies that share a name position) are one function, and alternative headers with distinct closing boundaries around a shared body are reported as separate functions. In merged files, file-level `cyclomaticComplexity` adds 1 per reported function, 1 per distinct decision across the file by original position (deduplicating shared-body decisions), and 1 when the file has top-level statements; each case label that closes a stack in some configuration counts at its own position; and `cognitiveBlocks` is empty (so CLI text and JSON `largestBlocks` omit block details). Locations, physical line counts, and duplication describe the submitted source.

The input is one file without build flags or included header contents, so external conditions can take any value. When finding the configurations that compile each arm reaches its work limit, the analysis reports a measurement error. To measure a particular build, supply its preprocessed source.

Subject to the C, C++, and C# preprocessor merge rules above, `measureCode` reports, per file:

- Physical LOC, code lines (with their line numbers), comment-only lines, and blank lines
- Per-function cognitive complexity (following the SonarSource specification, except its recursion
  increment, which is not counted; cross-validated against PMD's Java rules) with the up to three
  parts of the function adding the most to it (none when all of it comes from operator sequences
  and jumps outside any branching construct), plus the file-level total and maximum
- Per-function and per-file NCSS (non-commenting source statements), calibrated against PMD's
  `NcssCount` rule for Java and generalized to every supported language; unlike PMD, package and
  import declarations count, and statement-shaped content is counted uniformly in expression
  positions too
- Per-function and file-level nesting depth
- Per-function cyclomatic complexity (McCabe, own body only), counted as NIST SP 500-235 defines it:
  every decision and short-circuit operator adds one, one per case-labelled statement, plus the
  file total over McCabe's components (every function, every initializer block, decisions outside
  functions, and the module body of a file that runs top-level code)
- Per-function parameter counts and locations (name, the type, module, or object a function is a
  member of, node type, line span)
- Within-file duplication: copy-pasted blocks matched on normalized tokens (identifiers anonymized
  consistently, literals by kind, and literal-dense data tables excluded unless their values also
  match; dependency declarations such as imports, package clauses, `#include`s, re-exports, and
  `require`s carry no tokens, since every module must spell out its own), with adjacent matches around a small edit merged into gapped (Type-3) clone groups and
  near-miss (Type-3) clones matched by token-LCS similarity (tolerating reordered statements and
  copies embedded in added code), each copy with its line span, its matched lines, and its matched token count,
  plus duplicated line count and ratio; code standing on its own that copies only a part of larger
  copies is listed with that part of each of them
- Cross-file duplication (via `measureCrossFileDuplication`): copy-pasted blocks shared between
  files, matched with the same normalization (exact, gapped, and near-miss clones) and reported as
  groups with the file location, the matched lines, and the matched token count of each copy
- Halstead base counts, vocabulary, length, volume, difficulty (half the distinct operators times
  the total operands per distinct operand; 0 without operands), and effort (difficulty times
  volume), per function and per file
- Per-function DepDegree (Beyer & Fararooy 2010), approximated as the number of variable reads
  with a preceding same-name definition (declaration, assignment, or parameter) in the function —
  a file-local single-assignment approximation

Metrics that the validation literature shows to be weakly grounded or that invite misdirected
"improvements" (call-graph fan-in/fan-out, coupling and cohesion counts, maintainability index,
and similar) are intentionally not measured; see
[issue #44](https://github.com/WillBooster/code-gauge/issues/44) for the rationale and references.

## Supported languages

Built-in parsers cover JavaScript, JSX, TypeScript, TSX, Python 3, Go, Rust, Java, Kotlin, C#, Ruby,
C, and C++. The language set is fixed by design: every metric is calibrated per grammar, and
supporting arbitrary grammars would mean shipping incomplete metrics for them.

Python 2 syntax is unsupported. Tuple parameters can give a function the wrong name or parameter
count, and `print` and `exec` statements can change statement counts and Halstead metrics.

## Native (Rust) engine

Windows MSVC source builds also require LLVM’s `clang-cl` on PATH to compile the grammar scanners.

Parsing and every metric pass run in a Rust addon (tree-sitter); the thin TypeScript layer handles
the CLI, cross-file matching, and the Halstead float derivations. Releases include prebuilt addons
for Linux x64/arm64 (glibc and musl), macOS x64/arm64, and Windows x64, and a release that
includes them runs no install script. On other platforms, build the addon from the bundled sources inside the installed
package, which requires a [Rust toolchain](https://rustup.rs) (the runtime error message points
here too):

```sh
node node_modules/code-gauge/scripts/buildNative.mjs
```

In this repository, build it with `bun run build-native` and benchmark with `bun run benchmark`
(requires `bun run build` first).

## Programmatic API

```ts
import { measureCode } from 'code-gauge';

const metrics = measureCode(
  `
function score(value) {
  if (value < 0 || value == null) {
    return 0;
  }
  return value > 10 ? 10 : value;
}
`,
  { language: 'javascript' }
);

console.log(metrics.maxCognitiveComplexity);
```

`detectLanguage(filePath)` maps a file extension to a supported language (or `undefined`) with the
same table as the CLI, so `measureCode` can be fed arbitrary source files. Unlike the CLI scan, it
does not skip generated files (e.g. `.d.ts`, `.min.js`) or test files.

### Cloudflare Workers

Workers cannot load native addons, so the package's `workerd` export runs the same API on a
WebAssembly build of the Rust engine (about 4.9 MB gzipped). Wrangler resolves that export
automatically, and no `nodejs_compat` flag is needed:

```ts
import { measureCode } from 'code-gauge';

export default {
  async fetch(request: Request): Promise<Response> {
    const code = await request.text();
    return Response.json(measureCode(code, { language: 'typescript' }));
  },
};
```

Only the programmatic API is available; the CLI needs a file system and `git`. The Workers
runtime's stack limits nesting to a few thousand syntax-tree levels (the native addon allows
5,000); deeper sources fail with an error instead of being measured.

In this repository, build the WebAssembly module with `bun run build-wasm`. It downloads a
[wasi-sdk](https://github.com/WebAssembly/wasi-sdk) release for the grammars' C sources unless
`WASI_SDK_PATH` points to an installation of the same release.
