## Defect Scope

code-gauge serves open-source code. The rules below cover defects in how it handles the source code it is given (a wrong metric, a wrong duplicate, or a misread construct), which they call handling defects. Defects in its interface, configuration, or packaging are ordinary bugs that these rules leave alone.

- Any input is handled without crashing or failing to terminate.
- Apart from crashes and non-termination, a handling defect is in scope only when a real-world file reproduces it unmodified, or several such files together when the defect needs more than one, as a cross-file duplicate does. Each file must be published in a GitHub repository under a license that `test/unit/ossFixtures.test.ts` lists. For a handling defect that no such file reproduces, do not change the code, add a test, comment in a review, or file an issue.
- Reports backed by such a file are welcome. When you suspect a handling defect, as an author or as a reviewer, search open-source repositories for a file that reproduces it, and report the defect with the file's repository, commit, path, line, and license. Code written to exercise a parser, compiler, or analyzer (its tests and conformance suites), documentation, and deliberately unusual fixtures are not real-world code.
- A reproducing file permits a fix; it does not require one.
- The change that fixes a handling defect adds each reproducing file, unmodified apart from the LF line endings Git gives it, to `test/fixtures/oss/` with its entry in `manifest.json` and its license text under `LICENSES/`, and adds a test that runs code-gauge on those files and asserts only the behavior that was wrong. A crash or non-termination that no such file reproduces is fixed with a test input written for it.
- In a review, raise an in-scope handling defect only when the reviewed change caused it, and file any other in-scope handling defect as a new issue.
