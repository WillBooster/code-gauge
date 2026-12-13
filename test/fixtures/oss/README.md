# Real-world OSS fixture corpus

Verbatim single files from open-source projects, each pinned to a commit, used by the E2E tests to
measure every supported metric on real-world code, to compare the WebAssembly build with the
native addon on it, and to reproduce the defects that fixes were made for. Each file keeps its original
license header.

`manifest.json` records the repository, commit, path, and license of each file, and
`test/unit/ossFixtures.test.ts` compares every file with what that commit publishes.

The files are test fixtures only; they are not compiled into or distributed with the published
package (`files` in `package.json` covers `dist/` only).

## Licenses

The `LICENSES/` directory carries the verbatim upstream license text for every vendored file,
downloaded from the same commit (`<project>-<tag>.txt`), so each copy is accompanied by its copyright
and permission notice as those licenses require. Files whose header already embeds the full
license text (redis' `intset.c`) additionally have the project license alongside for completeness.
`requests-2.31.0-NOTICE.txt` is requests' Apache-2.0 NOTICE, and
`mattermost-webapp-5.39.0-NOTICE.txt` keeps the portion of Mattermost's Apache-2.0 NOTICE that
pertains to the vendored file (the third-party dependency list it also contains does not and is
omitted, as Apache-2.0 §4(d) permits).
