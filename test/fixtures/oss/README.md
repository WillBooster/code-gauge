# Real-world OSS fixture corpus

Verbatim single files from open-source projects, used by the E2E tests to measure every supported
metric on real-world code, to compare the WebAssembly build with the native addon on it, and to
reproduce the defects that fixes were made for.

`manifest.json` records the repository, commit, and path of each file, and
`test/e2e/ossFixtures.test.ts` compares every file with what that commit publishes.

The files are test fixtures only; they are not compiled into or distributed with the published
package (`files` in `package.json` covers `dist/` only).

## Licenses

`LICENSES/` holds the license text of each file's project and the notices that license requires a
copy to keep.
`requests-2.31.0-NOTICE.txt` is requests' Apache-2.0 NOTICE, and
`mattermost-webapp-5.39.0-NOTICE.txt` keeps the portion of Mattermost's Apache-2.0 NOTICE that
pertains to the vendored file (the third-party dependency list it also contains does not and is
omitted, as Apache-2.0 §4(d) permits).
`nlohmann-json-hedley-NOTICE.txt` keeps the copyright notices that nlohmann/json's MIT license
covers for `nlohmann-json-hedley.hpp`.
