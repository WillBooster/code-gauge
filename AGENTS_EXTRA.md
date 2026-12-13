## Defect Scope

code-gauge serves open-source code. The rules below cover defects in how it handles the source code it is given (a wrong metric, a wrong duplicate, or a misread construct), which they call handling defects. Defects in its interface, configuration, or packaging are ordinary bugs that these rules leave alone.

- Any input is handled without crashing or failing to terminate.
- Apart from crashes and non-termination, a handling defect is in scope only when real-world code published under an OSI-approved license reproduces it. For a handling defect that no such code reproduces, do not change the code, add a test, comment in a review, or file an issue.
- Reports backed by such code are welcome. When you suspect a handling defect, as an author or as a reviewer, search open-source repositories for code that reproduces it, and report the defect with that code's repository, commit, path, line, and license. Code written to exercise a parser, compiler, or analyzer (its tests and conformance suites), documentation, and deliberately unusual fixtures are not real-world code.
- In a review, raise an in-scope handling defect only when the reviewed change caused it, and file any other in-scope handling defect as a new issue.
