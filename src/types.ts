export type SupportedLanguage =
  | 'c'
  | 'cpp'
  | 'csharp'
  | 'go'
  | 'java'
  | 'javascript'
  | 'jsx'
  | 'kotlin'
  | 'python'
  | 'ruby'
  | 'rust'
  | 'typescript'
  | 'tsx';

export type LanguageName = SupportedLanguage | (string & {});

/**
 * A built-in language as enumerated by the API. Grammars and per-language node-type configuration
 * live in the Rust addon, so a definition only names the language and its accepted aliases.
 */
export interface LanguageDefinition {
  name: LanguageName;
  aliases?: readonly string[];
}

/** Detection settings for within-file and cross-file duplication. */
export interface DuplicationOptions {
  /** Minimum normalized token count for a region to be considered for duplication (default 40). */
  minTokens?: number;
  /**
   * Maximum normalized-token gap between two adjacent duplicate groups merged into one gapped
   * (Type-3) clone group (default 30). 0 disables merging. Applies to within-file and cross-file
   * detection: two near-identical regions in separate files that differ by one edited statement
   * merge into one cross-file group when each file's fragments are gap-adjacent.
   */
  maxGapTokens?: number;
  /**
   * Minimum similarity percent (1-100) for near-miss (Type-3) clone blocks, measured as the
   * token-level longest common subsequence relative to the larger block (NiCad-style per-fragment
   * similarity), also after putting both blocks' top-level statements in a canonical order (so
   * reordered copies match), or relative to the larger matched core when a copy is embedded in
   * added code. 100 disables near-miss detection and reports exact (Type-1/2) matches plus gapped
   * merges only (default 70). Applies to within-file and cross-file detection.
   */
  minSimilarityPercent?: number;
}

export interface MeasureOptions {
  language: LanguageName;
  includeSyntaxTree?: boolean;
  /** Duplication detection settings. */
  duplication?: DuplicationOptions;
}

export interface LineMetrics {
  total: number;
  code: number;
  comment: number;
  blank: number;
}

export interface HalsteadMetrics {
  distinctOperators: number;
  distinctOperands: number;
  totalOperators: number;
  totalOperands: number;
  vocabulary: number;
  length: number;
  volume: number;
  /**
   * (distinctOperators / 2) * (totalOperands / distinctOperands), i.e. effort / volume; 0 when
   * there are no operands.
   */
  difficulty: number;
  effort: number;
}

export interface CognitiveBlock {
  /** The name of the nested function the block is, when it is one with a name. */
  name?: string;
  startLine: number;
  endLine: number;
  cognitiveComplexity: number;
}

/** A conditional directive (`#if`, `#elif`, ...) and whether a preprocessor configuration satisfies its condition. */
export interface DirectiveCondition {
  line: number;
  satisfied: boolean;
}

export interface MaximizingConfigurations {
  cognitiveComplexity?: DirectiveCondition[];
  cyclomaticComplexity?: DirectiveCondition[];
  nestingDepth?: DirectiveCondition[];
}

export interface FunctionMetrics {
  name?: string;
  /**
   * The name of the declaration whose member a declared function (a method, an accessor, a
   * constructor, a function of a namespace or module) is, read from the syntax alone: a class,
   * struct, union, interface, enum, record, object, trait, namespace or module, or Rust `impl`
   * enclosing it, the receiver type of a Go method, or the object a Ruby singleton method or
   * singleton class names. A C++ owner is spelled with the namespaces and classes around it
   * (`ns::Rules`), whether the function is defined inside them or outside as `ns::Rules::decide`;
   * an unnamed or inline namespace and template arguments add nothing, and a friend defined in a class
   * belongs to the namespace around that class. Names are not looked up: a scope a definition
   * spells is taken as the enclosing scope of that name when there is one, also where C++ would
   * find a like-named member of it (`void gauge::f()` inside `namespace gauge` holding a
   * `struct gauge`).
   *
   * A function written as a value (a lambda, a closure, a function expression) is a member of
   * what the declaration binding it is declared in, as a declared function would be: the class of
   * a field it initializes, the declared namespace or module of a constant (a file is neither, so
   * a constant at its top level has no owner). A member of a JavaScript or TypeScript object literal is reached through the path
   * the object is bound to: `api` for `const api = { load() {} }`, `Rules.handlers` for the field
   * of a class, `api.admin` for the value of a property, `module.exports` for an assignment.
   *
   * Absent for a function without a name, for a function expression with a name of its own (which
   * is no member of what binds the expression), for one passed as an argument or assigned to a member,
   * for a function written as a value inside another function or bound to a plain name in a Ruby
   * class body (a local variable of that body), for a member of an anonymous class
   * or of an object literal bound to no name, and for a function local to an initializer block. So
   * a method of a class declared inside a function has it, as has a member of an object literal a
   * function binds to a local name (`api` for `const api = { run() {} }`), and a closure inside a
   * method does not.
   */
  containerName?: string;
  /**
   * The tree-sitter node type of the function (e.g. `method_declaration`, `arrow_function`,
   * `lambda_expression`), letting consumers distinguish declared methods from lambdas — e.g. to
   * sum cognitive complexity or NCSS, which already include nested lambdas in the enclosing
   * function, without double-counting them. `cyclomaticComplexity` covers the own body only, so
   * skipping lambdas drops their paths instead.
   */
  nodeType: string;
  startLine: number;
  startColumn: number;
  endLine: number;
  /** Exclusive end column, so functions can be tested for containment in each other. */
  endColumn: number;
  /**
   * McCabe cyclomatic complexity of the function's own body, counted from source as NIST SP 500-235
   * §4 prescribes: 1 plus one per decision (branch, loop, catch, ternary, pattern guard), per
   * short-circuit operator (`&&`, `||`, `and`, `or`) wherever it appears, and per case-labelled
   * statement or match arm (stacked labels share one; default and catch-all arms add none).
   * Full-evaluation operators and `throw` add nothing. Nested function bodies are excluded, so
   * summing over functions counts each decision once.
   */
  cyclomaticComplexity: number;
  cognitiveComplexity: number;
  /**
   * The parts of the function adding the most cognitive complexity, largest first (at most 3),
   * each with the complexity its span adds to this function: the outermost branching constructs
   * and nested functions of its body, where one that merely wraps most of the function (it holds
   * more than half of the function's complexity, and the blocks inside it hold at least three
   * quarters of its own) is replaced by the blocks inside it, unless it is a named function.
   */
  cognitiveBlocks: CognitiveBlock[];
  /**
   * For C, C++, and C#, per metric maximized over preprocessor configurations, the conditional
   * directives that the maximizing configuration evaluates and whose `#if`...`#endif` group
   * overlaps the function, in source order, so that the measured build can be reproduced. A
   * directive in a branch the configuration leaves out is not evaluated. Absent without such
   * directives.
   */
  maximizingConfigurations?: MaximizingConfigurations;
  nestingDepth: number;
  /**
   * Non-commenting source statements in the function, PMD-style: the declaration itself, each
   * statement, and each `else`/`case` label/`catch`/`finally` clause count 1; nested function and
   * class bodies are included, so summing over functions counts shared regions more than once.
   */
  ncss: number;
  parameterCount: number;
  /**
   * Halstead metrics of the function's whole subtree. Nested function bodies are included, so
   * summing over functions counts shared regions more than once (like ncss).
   */
  halstead: HalsteadMetrics;
  /**
   * Approximate def-use dependency degree (DepDegree, Beyer & Fararooy 2010): the number of
   * variable reads whose name has a preceding definition (declaration, assignment, or parameter)
   * within the same function. A file-local single-assignment approximation: each read is charged
   * one reaching definition.
   */
  depDegree: number;
}

/**
 * Within-file structural duplication: copy-pasted regions whose normalized token sequence repeats.
 * Identifiers are anonymized consistently by first-occurrence order and literals by kind, so
 * consistently renamed copies match.
 */
export interface DuplicationMetrics {
  /**
   * Number of redundant (extra) duplicated regions: sum over groups of (groupSize - 1) times the
   * matched fragments per occurrence, so merging a gapped clone's fragments into one group does
   * not halve duplicateBlockCount — an edited two-fragment pair still counts 2, exactly as its
   * unmerged fragments did.
   */
  duplicateBlockCount: number;
  /** Number of distinct normalized token sequences that appear more than once. */
  duplicateBlockGroupCount: number;
  /**
   * 1-based line ranges of every counted copy, grouped by shared normalized token sequence. A group
   * with a copy standing on its own also lists its copies that lie inside the copies of a larger
   * group; duplicateBlockCount counts those with the larger group only.
   */
  duplicateBlockGroups: DuplicateBlockOccurrence[][];
  /** Number of distinct lines covered by any counted duplicate occurrence (originals included). */
  duplicateLineCount: number;
  /**
   * The 1-based lines behind duplicateLineCount, sorted ascending: the union of the occurrences'
   * `lineNumbers`. Exposed so consumers combining within-file and cross-file coverage can union exact
   * line sets instead of over-counting from block bounding ranges (which include the unmatched gap
   * of a merged clone and comment/blank lines).
   */
  duplicateLineNumbers: number[];
  /**
   * duplicateLineCount / code lines (0 when the file has no code). Code lines are the denominator
   * because duplicated lines are counted from matched tokens, which only ever land on code lines;
   * dividing by total lines would let comment density deflate the ratio.
   */
  duplicationRatio: number;
  /** Normalized token count of the largest duplicated region, indicating how big the copied region is. */
  maxDuplicateBlockSize: number;
}

export interface DuplicateBlockOccurrence {
  endLine: number;
  /**
   * The 1-based code lines carrying the occurrence's matched tokens, sorted ascending: the lines
   * from startLine to endLine without comment-only and blank lines, the unmatched gap of a merged
   * clone, what lies between the matched cores of a near-miss block, and the lines of a near-miss
   * block or core no more than half of whose tokens its copies match, unless a part of it matched
   * exactly reaches them.
   */
  lineNumbers: number[];
  startLine: number;
  /**
   * The tokens of its matched runs (the gap of a merged clone is not counted), or of a near-miss
   * block or its matched cores with the edited tokens among them.
   */
  tokenCount: number;
}

export interface CodeMetrics {
  language: LanguageName;
  bytes: number;
  lines: LineMetrics;
  /** The 1-based lines counted in `lines.code` (neither blank nor comment-only), sorted ascending. */
  codeLineNumbers: number[];
  functions: FunctionMetrics[];
  /**
   * The file's cyclomatic complexity as McCabe's v = e - n + 2p over its components: the sum of
   * every function's value, plus 1 per initializer block (Java static/instance initializers, Kotlin
   * `init`, JavaScript/TypeScript class `static` blocks), plus the decisions outside functions,
   * plus 1 for the module body when
   * the file runs top-level code (always for JavaScript, TypeScript, Python, and Ruby; for C# and
   * Kotlin when the file has top-level statements, except a Kotlin file with parse errors, whose top
   * level the grammar cannot be trusted to have read correctly).
   */
  cyclomaticComplexity: number;
  cognitiveComplexity: number;
  maxCognitiveComplexity: number;
  nestingDepth: number;
  /** Non-commenting source statements in the whole file; every statement counts exactly once. */
  ncssCount: number;
  duplication: DuplicationMetrics;
  halstead: HalsteadMetrics;
  syntaxTree?: string;
}
