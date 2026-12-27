import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import path from 'node:path';

import { beforeAll, describe, expect, it } from 'vitest';

import {
  type CodeMetrics,
  collectCrossFileDuplicationFileData,
  collectFunctionTokenSequences,
  defaultMeasurer,
  measureCode,
  supportedLanguages,
} from '../../src/index.js';

// Cognitive complexity follows the SonarSource specification (cross-validated against PMD's Java
// rules during authoring); Halstead metrics are checked for internal consistency because every
// reference tool defines its own operator/operand model.

const fixturesDir = path.join(import.meta.dirname, '..', 'fixtures');

function readFixture(filename: string): string {
  return readFileSync(path.join(fixturesDir, filename), 'utf8');
}

interface LanguageCase {
  expected: {
    functionNames: string[];
    language: string;
    maxCognitiveComplexity: number;
  };
  fixture: string;
  language: string;
  name: string;
}

const languageCases: LanguageCase[] = [
  {
    name: 'JavaScript',
    language: 'javascript',
    fixture: 'sample.js',
    expected: { language: 'javascript', functionNames: ['score'], maxCognitiveComplexity: 3 },
  },
  {
    name: 'JSX',
    language: 'jsx',
    fixture: 'sample.jsx',
    expected: { language: 'jsx', functionNames: ['Card'], maxCognitiveComplexity: 1 },
  },
  {
    name: 'TypeScript',
    language: 'typescript',
    fixture: 'sample.ts',
    expected: { language: 'typescript', functionNames: ['choose'], maxCognitiveComplexity: 1 },
  },
  {
    name: 'TSX',
    language: 'tsx',
    fixture: 'sample.tsx',
    expected: { language: 'tsx', functionNames: ['Card'], maxCognitiveComplexity: 1 },
  },
  {
    name: 'Python',
    language: 'python',
    fixture: 'sample.py',
    expected: { language: 'python', functionNames: ['choose'], maxCognitiveComplexity: 1 },
  },
  {
    name: 'Go',
    language: 'go',
    fixture: 'sample.go',
    expected: { language: 'go', functionNames: ['choose'], maxCognitiveComplexity: 1 },
  },
  {
    name: 'Rust',
    language: 'rust',
    fixture: 'sample.rs',
    expected: { language: 'rust', functionNames: ['choose'], maxCognitiveComplexity: 1 },
  },
  {
    name: 'Java',
    language: 'java',
    fixture: 'sample.java',
    expected: { language: 'java', functionNames: ['choose'], maxCognitiveComplexity: 1 },
  },
  {
    name: 'Ruby',
    language: 'ruby',
    fixture: 'sample.rb',
    expected: { language: 'ruby', functionNames: ['choose'], maxCognitiveComplexity: 1 },
  },
  {
    name: 'C',
    language: 'c',
    fixture: 'sample.c',
    expected: { language: 'c', functionNames: ['choose'], maxCognitiveComplexity: 1 },
  },
  {
    name: 'C++',
    language: 'cpp',
    fixture: 'sample.cpp',
    expected: { language: 'cpp', functionNames: ['choose'], maxCognitiveComplexity: 1 },
  },
  {
    name: 'C#',
    language: 'csharp',
    fixture: 'sample.cs',
    expected: { language: 'csharp', functionNames: ['choose'], maxCognitiveComplexity: 1 },
  },
  {
    name: 'Kotlin',
    language: 'kotlin',
    fixture: 'sample.kt',
    expected: { language: 'kotlin', functionNames: ['choose'], maxCognitiveComplexity: 1 },
  },
];

describe('measureCode: per-language parsing', () => {
  it('counts C++ implementations whose bodies are visible in the source', () => {
    const code = `struct Reader {
      int read() FORWARD_BODY(value)
      int value;
      void reset() REQUIRES(lock) {}
    };`;
    expect(measureCode(code, { language: 'cpp' }).functions.map((fn) => fn.name)).toEqual(['reset']);
  });

  for (const testCase of languageCases) {
    it(`measures ${testCase.name} code from the syntax tree`, () => {
      const code = readFixture(testCase.fixture);
      const metrics = measureCode(code, { language: testCase.language });

      expect(metrics.language).toBe(testCase.expected.language);
      expect(metrics.bytes).toBe(Buffer.byteLength(code));
      expect(metrics.lines.total).toBe(code.split('\n').length);
      expect(metrics.lines.code).toBeGreaterThan(0);
      expect(metrics.functions.map((fn) => fn.name)).toEqual(testCase.expected.functionNames);
      expect(metrics.maxCognitiveComplexity).toBe(testCase.expected.maxCognitiveComplexity);
      expect(metrics.cognitiveComplexity).toBeGreaterThanOrEqual(metrics.maxCognitiveComplexity);
      expect(metrics.ncssCount).toBeGreaterThan(0);
    });
  }
});

describe('measureCode: line, complexity, and Halstead metrics', () => {
  it('measures line counts, complexity, and Halstead metrics together', () => {
    const code = readFixture('sample.js');

    const metrics = measureCode(code, { language: 'javascript' });

    expect(metrics.lines).toEqual({
      total: 10,
      code: 7,
      comment: 1,
      blank: 2,
    });
    expect(metrics.functions[0]).toMatchObject({
      name: 'score',
      startLine: 3,
      endLine: 9,
      cognitiveComplexity: 3,
    });
    expect(metrics.cognitiveComplexity).toBe(3);
    expect(metrics.halstead.length).toBeGreaterThan(0);
    expect(metrics.halstead.volume).toBeGreaterThan(0);
  });

  it('keeps Halstead sub-metrics internally consistent', () => {
    const metrics = measureCode(readFixture('cognitiveNesting.js'), { language: 'javascript' });
    const halstead = metrics.halstead;

    expect(halstead.vocabulary).toBe(halstead.distinctOperators + halstead.distinctOperands);
    expect(halstead.length).toBe(halstead.totalOperators + halstead.totalOperands);
    expect(halstead.volume).toBeCloseTo(halstead.length * Math.log2(halstead.vocabulary), 5);
    expect(halstead.difficulty).toBeCloseTo(
      (halstead.distinctOperators / 2) * (halstead.totalOperands / halstead.distinctOperands),
      5
    );
    expect(halstead.effort).toBeCloseTo(halstead.difficulty * halstead.volume, 5);
  });

  it('measures multiple functions and reports the maximum function complexity', () => {
    const code = readFixture('multiple-functions.js');

    const metrics = measureCode(code, { language: 'javascript' });

    expect(metrics.functions.map((fn) => fn.name)).toEqual(['simple', 'complex']);
    // Pinned values: `complex` holds one `if` and one ternary (1 point each); `simple` has none.
    expect(metrics.functions.map((fn) => fn.cognitiveComplexity)).toEqual([0, 2]);
    expect(metrics.maxCognitiveComplexity).toBe(2);
  });
});

// Issue #22 items 1-4: the SonarSource cognitive-complexity model, verified per rule.
function cognitiveOf(code: string, language = 'javascript'): number | undefined {
  return measureCode(code, { language }).functions[0]?.cognitiveComplexity;
}

const cppBranch = (head: string): string => `  } ${head} {\n    return 0;\n`;
const cppChain = (branches: string): string => `int f(int x) {\n  if (x < 0) {\n    return -1;\n${branches}  }\n}\n`;

function cppBranchMetrics(code: string): number[] {
  const [fn] = measureCode(code, { language: 'cpp' }).functions;
  return [fn?.cyclomaticComplexity ?? -1, fn?.cognitiveComplexity ?? -1, fn?.ncss ?? -1];
}

describe('measureCode: cognitive complexity and nesting', () => {
  // classify(): for (+1) → if with `&&` (+2 nesting, +1 logical) → nested if (+3) with plain else
  // (+1) = 8 per the strict SonarSource model (issue #22).
  it('charges a nesting surcharge on nested decisions', () => {
    const metrics = measureCode(readFixture('cognitiveNesting.js'), { language: 'javascript' });

    const classify = metrics.functions[0];
    expect(classify).toMatchObject({
      name: 'classify',
      cognitiveComplexity: 8,
      nestingDepth: 3,
      parameterCount: 1,
    });
    expect(metrics.maxCognitiveComplexity).toBe(8);
    expect(metrics.nestingDepth).toBe(3);
  });

  it('counts a run of identical boolean operators once and each operator change once more', () => {
    expect(cognitiveOf('function f(a,b){ if (a && b) return 1; }')).toBe(2);
    expect(cognitiveOf('function f(a,b,c){ if (a && b && c) return 1; }')).toBe(2);
    expect(cognitiveOf('function f(a,b,c){ if (a && (b && c)) return 1; }')).toBe(2);
    expect(cognitiveOf('function f(a,b,c){ if (a && b || c) return 1; }')).toBe(3);
    expect(cognitiveOf('function f(a,b,c,d){ if (a && b || c && d) return 1; }')).toBe(4);
  });

  it('adds one flat point for a plain else, without a nesting surcharge', () => {
    expect(cognitiveOf('function f(a){ if (a) { return 1; } else { return 2; } }')).toBe(2);
    expect(cognitiveOf('function f(a,b){ if (a) { return 1; } else if (b) { return 2; } else { return 3; } }')).toBe(3);
    // The else is flat even when the if is nested (if +1, inner if +2, else +1, not +3).
    expect(cognitiveOf('function f(a,b){ if (a) { if (b) { return 1; } else { return 2; } } }')).toBe(4);
    expect(cognitiveOf('def f(a):\n    if a:\n        return 1\n    else:\n        return 2\n', 'python')).toBe(2);
    expect(cognitiveOf('def f(a)\n  if a\n    1\n  else\n    2\n  end\nend\n', 'ruby')).toBe(2);
    // A C++ attribute on the if of an `else if` keeps it a flat continuation, even with a comment
    // between the attribute and the if.
    for (const note of ['', '/* hint */ ', '// hint\n']) {
      expect(
        cognitiveOf(
          `int f(int a, int b) { if (a) { return 1; } else [[likely]] ${note}if (b) { return 2; } else { return 3; } }`,
          'cpp'
        )
      ).toBe(3);
    }
  });

  it('measures C++ else branches spliced in by preprocessor conditionals like a plain chain', () => {
    // libc++ guards optional branches this way: the conditional closes the if block and continues
    // the else chain, so the parser cannot nest the branch inside an else clause.
    const cases: [guardedHeads: string[], trailingHeads: string[]][] = [
      [['else if (x == 0)'], ['else']],
      [['else if (x == 0)', 'else if (x == 1)'], ['else']],
      [['else if (x == 0)'], []],
      [['else'], []],
      // C++23 code guards this with __cpp_if_consteval; it has an `if` token but no condition field.
      [['else if consteval'], ['else']],
      [['else [[likely]] if (x == 0)'], ['else']],
      [['else [[unlikely]] if (x == 0)'], []],
    ];
    for (const [guardedHeads, trailingHeads] of cases) {
      // `#if 1` makes no branch of its own, so only the spliced chain counts.
      const guarded = guardedHeads.map((head) => `#if 1\n${cppBranch(head)}#endif\n`).join('');
      const trailing = trailingHeads.map(cppBranch).join('');
      expect(cppBranchMetrics(cppChain(guarded + trailing))).toEqual(
        cppBranchMetrics(cppChain([...guardedHeads, ...trailingHeads].map(cppBranch).join('')))
      );
    }
  });

  // Sonar's written spec adds +1 per function in a recursion cycle, but code-gauge intentionally
  // omits it (issue #22): mainstream implementations (PMD, SonarQube analyzers) do not charge
  // recursion. This pins the decided behavior.
  it('does not add cognitive complexity for direct or mutual recursion', () => {
    expect(cognitiveOf('function f(n){ if (n <= 1) return 1; return n * f(n - 1); }')).toBe(1);
    const mutual = measureCode(
      'function even(n){ return n === 0 || odd(n - 1); }\nfunction odd(n){ return n !== 0 && even(n - 1); }\n',
      {
        language: 'javascript',
      }
    );
    expect(mutual.functions.map((fn) => fn.cognitiveComplexity)).toEqual([1, 1]);
    expect(mutual.maxCognitiveComplexity).toBe(1);
  });
});

describe('measureCode: NCSS (non-commenting source statements)', () => {
  // The same 4-statement `choose` function (declaration + if + two returns) is fixtured in every
  // supported language, so PMD-style NCSS must agree across grammars.
  const sampleFixtures: Record<string, string> = {
    c: 'sample.c',
    cpp: 'sample.cpp',
    csharp: 'sample.cs',
    go: 'sample.go',
    java: 'sample.java',
    kotlin: 'sample.kt',
    python: 'sample.py',
    ruby: 'sample.rb',
    rust: 'sample.rs',
    typescript: 'sample.ts',
  };
  for (const [language, fixture] of Object.entries(sampleFixtures)) {
    it(`counts the shared choose() fixture as 4 statements in ${language}`, () => {
      const metrics = measureCode(readFixture(fixture), { language });
      const choose = metrics.functions.find((fn) => fn.name === 'choose');
      expect(choose?.ncss).toBe(4);
    });
  }

  it('does not double-count exported declarations in TypeScript', () => {
    const metrics = measureCode('export const a = 1;\nexport function f() {\n  return a;\n}\n', {
      language: 'typescript',
    });
    // export const (1) + function declaration (1) + return (1); the export wrappers add nothing.
    expect(metrics.ncssCount).toBe(3);
    expect(measureCode('export namespace N {}', { language: 'typescript' }).ncssCount).toBe(1);
    expect(measureCode('export declare function f(): void;', { language: 'typescript' }).ncssCount).toBe(1);
  });

  it('counts a TypeScript index signature declared in a class like a field', () => {
    for (const language of ['typescript', 'tsx']) {
      for (const member of ['[key: string]: number;', 'static readonly [key: string]: number;']) {
        expect(measureCode(`class R { ${member} }`, { language }).ncssCount).toBe(
          measureCode('class R { field: number; }', { language }).ncssCount
        );
      }
    }
  });

  it('counts Go type members only inside named type declarations', () => {
    const named = measureCode('package p\ntype T struct {\n\ta int\n\tb string\n}\n', { language: 'go' });
    // package (1) + type (1) + two fields.
    expect(named.ncssCount).toBe(4);
    const anonymous = measureCode(
      'package p\nfunc f() {\n\tvar x struct {\n\t\ta int\n\t\tb string\n\t}\n\t_ = x\n}\n',
      {
        language: 'go',
      }
    );
    // package (1) + func (1) + var (1) + assignment (1); inline anonymous members are part of the var.
    expect(anonymous.ncssCount).toBe(4);
  });

  it('counts else, case labels, catch, and finally but not try, braces, or comments', () => {
    const code = [
      'function f(x) {',
      '  // comment only',
      '  try {',
      '    switch (x) {',
      '      case 1:',
      '        x += 1;',
      '        break;',
      '      default:',
      '        x -= 1;',
      '    }',
      '  } catch (error) {',
      '    x = 0;',
      '  } finally {',
      '    x += 2;',
      '  }',
      '  if (x > 0) {',
      '    x -= 3;',
      '  } else {',
      '    x = 4;',
      '  }',
      '  return x;',
      '}',
    ].join('\n');
    const metrics = measureCode(code, { language: 'javascript' });
    // function 1 + switch 1 + case 1 + stmt 1 + break 1 + default 1 + stmt 1 + catch 1 + stmt 1 +
    // finally 1 + stmt 1 + if 1 + stmt 1 + else 1 + stmt 1 + return 1 = 16 (try adds 0).
    expect(metrics.ncssCount).toBe(16);
    expect(metrics.functions[0]?.ncss).toBe(16);
  });

  it('counts Ruby bodies positionally, including rescue and ensure clauses', () => {
    const code = [
      'def load(path)',
      '  data = read(path)',
      '  parse(data)',
      'rescue IOError => error',
      '  log(error)',
      'ensure',
      '  cleanup',
      'end',
    ].join('\n');
    const metrics = measureCode(code, { language: 'ruby' });
    // def 1 + assignment 1 + call 1 + rescue 1 + call 1 + ensure 1 + call 1 = 7.
    expect(metrics.ncssCount).toBe(7);
  });

  it('counts Rust trailing block expressions as statements', () => {
    const code = 'fn add(left: i32, right: i32) -> i32 {\n    let sum = left + right;\n    sum\n}\n';
    const metrics = measureCode(code, { language: 'rust' });
    // fn 1 + let 1 + trailing expression 1.
    expect(metrics.ncssCount).toBe(3);
    // A `?` tail (Rust's `try_expression`, a node kind Kotlin's try shares) counts the same way.
    const fallible = 'fn load(path: &str) -> Result<i32, Error> {\n    let text = read(path)?;\n    parse(&text)?\n}\n';
    expect(measureCode(fallible, { language: 'rust' }).ncssCount).toBe(3);
    // A labeled block (`label`, a node kind Kotlin's `outer@` shares) counts like a labeled
    // statement: fn 1 + label 1 + let 1 + if 1 + break 1 + trailing 0 1 + trailing block 1.
    const labeled =
      "fn f() -> i32 {\n    'outer: {\n        let x = 1;\n        if x > 0 {\n            break 'outer x;\n        }\n        0\n    }\n}\n";
    expect(measureCode(labeled, { language: 'rust' }).ncssCount).toBe(7);
  });

  it('excludes for-header declarations, matching PMD', () => {
    const code = 'class A {\n  void f(int n) {\n    for (int i = 0; i < n; i++) {\n      use(i);\n    }\n  }\n}\n';
    const metrics = measureCode(code, { language: 'java' });
    // class 1 + method 1 + for 1 + call statement 1; `int i = 0` belongs to the for header.
    expect(metrics.ncssCount).toBe(4);
  });

  it('counts Kotlin bodies positionally, including bare else, when entries, and accessors', () => {
    const code = [
      'class K(val x: Int) {',
      '  val y: Int',
      '    get() = x + 1',
      '  var z = 0',
      '    private set',
      '  fun f(a: Int): String {',
      '    if (a > 1) return "big" else if (a > 0) return "small" else return "none"',
      '  }',
      '  fun g(a: Int) = when (a) {',
      '    0 -> "zero"',
      '    else -> "other"',
      '  }',
      '}',
    ].join('\n');
    const metrics = measureCode(code, { language: 'kotlin' });
    // class 1 + val y 1 + getter 1 + its expression 1 + var z 1 (visibility-only setter 0) +
    // fun f 1 + if 1 + return 1 + else 1 + nested if 1 + return 1 + else 1 + return 1 +
    // fun g 1 + when 1 + two entries 2 + two entry bodies 2 = 19.
    expect(metrics.ncssCount).toBe(19);
    expect(metrics.functions.map((fn) => [fn.name, fn.ncss])).toEqual([
      ['y.get', 2],
      ['f', 8],
      ['g', 6],
    ]);
  });

  it('counts C# members, expression bodies, and switch sections like their Java counterparts', () => {
    const code = [
      'class C',
      '{',
      '    public int X { get; set; }',
      '    public int Y => X * 2;',
      '    int F(int a)',
      '    {',
      '        switch (a)',
      '        {',
      '            case 0: return 0;',
      '            default: return a > 1 ? 1 : -1;',
      '        }',
      '    }',
      '}',
    ].join('\n');
    const metrics = measureCode(code, { language: 'csharp' });
    // class 1 + X 1 + get 1 + set 1 + Y 1 + arrow body 1 + F 1 + switch 1 + case 1 + return 1 +
    // default 1 + return 1 = 12; auto-property accessors are not functions, while the
    // expression-bodied property is its own getter. F: switch (+1) and a ternary nested in its
    // section (+2).
    expect(metrics.ncssCount).toBe(12);
    expect(metrics.functions.map((fn) => [fn.name, fn.ncss, fn.cognitiveComplexity])).toEqual([
      ['Y.get', 2, 0],
      ['F', 6, 3],
    ]);
  });

  it('measures C# expression-bodied members and indexer accessors as functions', () => {
    const code = [
      'class A',
      '{',
      '    private int x;',
      '    public int Sum => x > 0 ? (x > 5 ? 1 : 2) : 3;',
      '    public int this[int i] => i > 0 ? 1 : 2;',
      '    public int Ok { get { if (x > 0) return 1; return 0; } }',
      '}',
      'class B',
      '{',
      '    int n;',
      '    public int this[int i] { get { return n + i; } set { n = i + value; } }',
      '}',
    ].join('\n');
    const metrics = measureCode(code, { language: 'csharp' });
    // Sum: ternary (+1) with a nested ternary (+2); the accessor-list property `Ok` is not a
    // function boundary, so its getter's `if` is charged +1, not as a nested function. Block-bodied
    // indexer accessors read the indexer's parameter (and a setter the implicit `value`) without
    // declaring them in their own subtree.
    expect(metrics.functions.map((fn) => [fn.name, fn.cognitiveComplexity, fn.parameterCount, fn.depDegree])).toEqual([
      ['Sum.get', 3, 0, 0],
      ['this.get', 1, 1, 1],
      ['Ok.get', 1, 0, 0],
      ['this.get', 0, 1, 1],
      ['this.set', 0, 1, 2],
    ]);
  });
});

// The same classify() function — a loop holding an if/else-if/else chain with a boolean sequence,
// followed by a three-way switch — is fixtured in every supported language, so the cross-language
// metrics that follow one specification (cognitive complexity, nesting, parameters) must agree
// exactly, and the language-specific ones are pinned per grammar so a catalog omission surfaces.
describe('measureCode: cross-language parity on the shared classify() fixture', () => {
  const parityDir = path.join(fixturesDir, 'parity');
  // for (+1) + if nested once (+2) + `&&` (+1) + `else if` (+1) + else (+1) + switch (+1) = 7.
  const expectedCognitiveComplexity = 7;
  const expectedNestingDepth = 2;
  // NCSS is 17 where `else if` is an else clause plus a nested if (two statements) and 16 where the
  // grammar has a single elif/elsif clause. DepDegree counts 10 def-use pairs (items, limit, and
  // total/item reads) except in C, which reads `items[i]` through an index variable.
  const expectations: Record<string, { extension: string; ncss: number; depDegree: number }> = {
    c: { extension: 'c', ncss: 17, depDegree: 15 },
    cpp: { extension: 'cpp', ncss: 17, depDegree: 10 },
    csharp: { extension: 'cs', ncss: 17, depDegree: 10 },
    go: { extension: 'go', ncss: 17, depDegree: 10 },
    java: { extension: 'java', ncss: 17, depDegree: 10 },
    javascript: { extension: 'js', ncss: 17, depDegree: 10 },
    jsx: { extension: 'jsx', ncss: 17, depDegree: 10 },
    kotlin: { extension: 'kt', ncss: 17, depDegree: 10 },
    python: { extension: 'py', ncss: 16, depDegree: 10 },
    ruby: { extension: 'rb', ncss: 16, depDegree: 10 },
    rust: { extension: 'rs', ncss: 17, depDegree: 10 },
    typescript: { extension: 'ts', ncss: 17, depDegree: 10 },
    tsx: { extension: 'tsx', ncss: 17, depDegree: 10 },
  };

  it('covers every supported language', () => {
    expect(Object.keys(expectations).toSorted()).toEqual([...supportedLanguages].toSorted());
  });

  for (const [language, { extension, ncss, depDegree }] of Object.entries(expectations)) {
    it(`measures classify() identically in ${language}`, () => {
      const code = readFileSync(path.join(parityDir, `parity.${extension}`), 'utf8');
      const metrics = measureCode(code, { language, includeSyntaxTree: true });

      expect(metrics.syntaxTree).not.toMatch(/\((?:ERROR|MISSING)/u);
      expect(metrics.functions).toHaveLength(1);
      expect(metrics.functions[0]).toMatchObject({
        name: 'classify',
        cognitiveComplexity: expectedCognitiveComplexity,
        nestingDepth: expectedNestingDepth,
        parameterCount: 2,
        ncss,
        depDegree,
      });
      expect(metrics.maxCognitiveComplexity).toBe(expectedCognitiveComplexity);
      expect(metrics.cognitiveComplexity).toBe(expectedCognitiveComplexity);
      expect(metrics.nestingDepth).toBe(expectedNestingDepth);
    });
  }
});

// Clone-pair builders for the fingerprinting tests: a C#/Kotlin function whose receiver is named by
// the caller, and a Kotlin function whose infix operator is named by the caller.
const csharpReceiverClone = (receiver: string): string =>
  `class ${receiver}Sink { void Run(int a) { ${receiver}.WriteLine(a); ${receiver}.WriteLine(a + 1); ${receiver}.WriteLine(a + 2); ${receiver}.WriteLine(a + 3); ${receiver}.WriteLine(a + 4); ${receiver}.WriteLine(a + 5); } }\n`;
const kotlinReceiverClone = (receiver: string): string =>
  `fun ${receiver}Run(a: Int) { ${receiver}.log(a); ${receiver}.log(a + 1); ${receiver}.log(a + 2); ${receiver}.log(a + 3); ${receiver}.log(a + 4); ${receiver}.log(a + 5) }\n`;
const kotlinReferenceClone = (receiver: string): string =>
  `fun ${receiver}Run(a: Int) { use(${receiver}::size, a); use(${receiver}::first, a + 1); use(${receiver}::last, a + 2); use(${receiver}::count, a + 3); use(${receiver}::sum, a + 4); use(${receiver}::max, a + 5) }\n`;
const kotlinInfixClone = (name: string, operator: string): string =>
  `fun ${name}(a: Int, b: Int, c: Int, d: Int): Int { val first = a ${operator} b; val second = c ${operator} d; val third = first ${operator} second; val fourth = a ${operator} d; val fifth = b ${operator} c; val sixth = fourth ${operator} fifth; return third ${operator} sixth ${operator} fifth }\n`;

// A Rust function matching on the caller's enum variant, so a copy differing only in the variant
// name can be compared.
const rustVariantClone = (variant: string): string =>
  `fn ${variant}Sum(items: &[Shape]) -> i32 {\n    let mut total = 0;\n    for item in items {\n        match item {\n            ${variant}(a) => total += a,\n            ${variant}(a) if *a > 1 => total -= a,\n            _ => total += 1,\n        }\n    }\n    total\n}\n`;

// A C# data table of 24 equal string values, spelled with the caller's quoting (`"v"` or `@"v"`).
const csharpStringTable = (name: string, quote: (value: string) => string): string =>
  `class ${name} { static string[] Values() { return new[] { ${Array.from({ length: 24 }, (_, index) => quote(`v${index}`)).join(', ')} }; } }\n`;
const ordinaryString = (value: string): string => `"${value}"`;
const verbatimString = (value: string): string => `@"${value}"`;

// A Kotlin function whose accumulator is named by the caller, so a copy renamed to a soft keyword
// (`value`) can be compared against the `count` original.
const kotlinSumClone = (name: string): string =>
  `fun ${name}Sum(items: List<Int>, limit: Int): Int {\n  var ${name} = 0\n  for (item in items) {\n    if (item > limit) {\n      ${name} = ${name} + item\n    } else {\n      ${name} = ${name} - 1\n    }\n  }\n  return ${name} * 2 + limit\n}\n`;

describe('measureCode: grammar-specific token handling', () => {
  it('classifies Kotlin block comments and C# doc comments as comment lines', () => {
    const kotlin = 'package p\n\n/* one\n   two */\nval x = 1 // trailing\n/** doc */\nfun f() = x\n';
    expect(measureCode(kotlin, { language: 'kotlin' }).lines).toEqual({ total: 8, code: 3, comment: 3, blank: 2 });

    const csharp = '/// <summary>Doc</summary>\nclass A\n{\n    /* block */\n    int x; // trailing\n}\n';
    expect(measureCode(csharp, { language: 'csharp' }).lines).toEqual({ total: 7, code: 4, comment: 2, blank: 1 });
  });

  it('binds parameters and pattern variables per grammar without misreading default values', () => {
    // Kotlin default values are siblings of their parameter: `a` in `b: Int = a` is a read (f: a
    // defined, a read, b defined, a and b read = 3), and a file-level name used as a default
    // (`limit`) must not become a function-scope definition (g equals h).
    const kotlin =
      'fun f(a: Int, b: Int = a): Int { return a + b }\n' +
      'fun g(b: Int = limit): Int { return b + limit }\n' +
      'fun h(b: Int): Int { return b + limit }\n';
    expect(measureCode(kotlin, { language: 'kotlin' }).functions.map((fn) => fn.depDegree)).toEqual([3, 1, 1]);
    // A class parameter nests its default inside the parameter node; that default is a read too.
    const classDefault = 'fun f(): Int {\n  class A(val y: Int = unknown)\n  return unknown\n}\n';
    expect(measureCode(classDefault, { language: 'kotlin' }).functions[0]?.depDegree).toBe(0);

    // A C# bare lambda parameter (`implicit_parameter`) is an identifier like a parenthesized one;
    // LINQ range variables (`join y`, `into ys`, `let z`) and pattern designations (`is { } r`)
    // define like declarations.
    const csharp = [
      'class A',
      '{',
      '    void F(int[] xs, object o)',
      '    {',
      '        System.Func<int, int> g = x => x + x;',
      '        System.Func<int, int> h = (y) => y + y;',
      '        var q = from x in xs join y in xs on x equals y into ys let z = x select z;',
      '        if (o is { } r) return r.GetHashCode();',
      '    }',
      '}',
    ].join('\n');
    const metrics = measureCode(csharp, { language: 'csharp' });
    expect(metrics.functions.map((fn) => [fn.name, fn.depDegree])).toEqual([
      // xs (twice), x (`on x`, `let z = x`), y (`equals y`), z (`select z`), o (`o is`), r
      // (`r.GetHashCode`) = 8 reads with a preceding definition, plus the 4 pairs of the two
      // nested lambdas, whose content is attributed to the enclosing function as well.
      ['F', 12],
      ['g', 2],
      ['h', 2],
    ]);
  });

  it('treats Kotlin soft keywords used as names (value, data) as identifiers', () => {
    // Both parameters are read twice; a keyword token in identifier position must still pair up.
    const code = 'fun f(value: Int, data: Int): Int {\n  return value + value + data + data\n}\n';
    expect(measureCode(code, { language: 'kotlin' }).functions[0]?.depDegree).toBe(4);

    // Renaming `count` to `value` must keep the copies clones: identifiers are anonymized alike.
    const metrics = measureCode(kotlinSumClone('count') + kotlinSumClone('value'), {
      language: 'kotlin',
      duplication: { minTokens: 30 },
    });
    expect(metrics.duplication.duplicateBlockGroupCount).toBe(1);
  });

  it('names C# and Kotlin members that carry no usable name field', () => {
    const csharp = [
      'class A',
      '{',
      '    int n;',
      '    public int N { get { return n; } set { n = value; } }',
      '    public int this[int i] => i;',
      '    public int Twice => n * 2;',
      '    ~A() { }',
      '    public static A operator +(A a, A b) => a;',
      '    public static implicit operator int(A a) => 1;',
      '    void F() { System.Func<int, int> g = x => x; int Local() => 1; }',
      '}',
    ].join('\n');
    expect(measureCode(csharp, { language: 'csharp' }).functions.map((fn) => fn.name)).toEqual([
      'N.get',
      'N.set',
      'this.get',
      'Twice.get',
      '~A',
      'operator +',
      'operator int',
      'F',
      'g',
      'Local',
    ]);

    const kotlin = [
      'class A(seed: Int) {',
      '  constructor() : this(0)',
      '  val size: Int',
      '    // computed',
      '    get() = 1',
      '  var name = "a"',
      '    set(value) { field = value }',
      '  val f = { x: Int -> x }',
      '  val labeled = tag@ { x: Int, /* second */ y: Int -> x + y }',
      '  fun g() = listOf(1).map { it * 2 }',
      '}',
    ].join('\n');
    const metrics = measureCode(kotlin, { language: 'kotlin' });
    expect(metrics.functions.map((fn) => fn.name)).toEqual([
      'A',
      'size.get',
      'name.set',
      'f',
      'labeled',
      'g',
      undefined,
    ]);
    // The comment inside the lambda's parameter list is not a parameter.
    expect(metrics.functions.find((fn) => fn.name === 'labeled')?.parameterCount).toBe(2);
  });

  it('keeps static receivers and Kotlin infix functions verbatim when fingerprinting clones', () => {
    const exact = { minSimilarityPercent: 100, maxGapTokens: 0 };
    const groups = (code: string, language: string): number =>
      measureCode(code, { language, duplication: exact }).duplication.duplicateBlockGroupCount;
    // Java's PascalCase static-receiver rule: `Console.WriteLine` and `Logger.WriteLine` differ.
    expect(groups(csharpReceiverClone('Console') + csharpReceiverClone('Logger'), 'csharp')).toBe(0);
    expect(groups(kotlinReceiverClone('Console') + kotlinReceiverClone('Logger'), 'kotlin')).toBe(0);
    // Renamed instance receivers still match, including bound callable-reference receivers.
    expect(groups(kotlinReceiverClone('console') + kotlinReceiverClone('logger'), 'kotlin')).toBe(1);
    expect(groups(kotlinReferenceClone('xs') + kotlinReferenceClone('ys'), 'kotlin')).toBe(1);
    expect(groups(kotlinReferenceClone('xs') + kotlinReferenceClone('Registry'), 'kotlin')).toBe(0);
    // An infix function name (`a and b` vs `a or b`) is an API name, like `a.and(b)`.
    expect(groups(kotlinInfixClone('maskAnd', 'and') + kotlinInfixClone('maskOr', 'or'), 'kotlin')).toBe(0);
    expect(groups(kotlinInfixClone('maskAnd', 'and') + kotlinInfixClone('maskBoth', 'and'), 'kotlin')).toBe(1);
  });

  it('reports declarations from both C# conditional arms at their physical lines', () => {
    const code = [
      '#if FEATURE',
      'class A { int Run() { return 1; } }',
      '#else',
      'class B { int Get() { return 2; } }',
      '#pragma warning disable CS0168',
      '#endif',
    ].join('\n');
    expect(measureCode(code, { language: 'csharp' }).functions.map((fn) => [fn.name, fn.startLine])).toEqual([
      ['Run', 2],
      ['Get', 4],
    ]);
  });

  it.each(['c', 'cpp', 'csharp'])('counts the code of every arm of a function in %s', (language) => {
    const source = [
      'int f(int x) {',
      '#if FEATURE',
      '  if (x > 1) return 1;',
      '  if (x > 2) return 2;',
      '#else',
      '  if (x > 3) return 3;',
      '#endif',
      '#if !FEATURE',
      '  if (x > 4) return 4;',
      '  if (x > 5) return 5;',
      '  if (x > 6) return 6;',
      '#endif',
      '  return 0;',
      '}',
    ].join('\n');
    const code = language === 'csharp' ? `class Example {\n${source}\n}` : source;
    const metrics = measureCode(code, { language });
    // Six `if` statements, the `#if` of each group, and no path for `#else`.
    expect(metrics.cyclomaticComplexity).toBe(9);
    expect(metrics.functions).toMatchObject([{ name: 'f', cyclomaticComplexity: 9 }]);
  });

  it('counts a single C# top-level body when independent guards enable multiple statements', () => {
    const code = `#if FIRST
if (a) Print(a);
#endif
#if SECOND
if (b) Print(b);
#endif`;
    expect(measureCode(code, { language: 'csharp' }).cyclomaticComplexity).toBe(3);
  });

  it.each(['c', 'cpp'])('measures alternative signatures with their shared body as one function in %s', (language) => {
    const source = `#ifndef API_H
#define API_H
#ifdef WIDE
int wide_sum(long n)
#else
int narrow_sum(int n)
#endif
{
#ifdef CHECKED
  if (n) return n;
#endif
  return 0;
}
#endif`;
    const metrics = measureCode(source, { language });
    // The `#ifdef CHECKED` in the body counts like an `if`; the groups outside it add nothing.
    expect(metrics.functions.map((fn) => [fn.name, fn.startLine, fn.endLine, fn.cyclomaticComplexity])).toEqual([
      ['narrow_sum', 4, 13, 3],
    ]);
    expect(metrics.cyclomaticComplexity).toBe(3);
  });

  it('includes the C17 configuration where true is an undefined preprocessing name', () => {
    const code = `int check(int x) {
#if true
      if (x) return 1;
#else
      if (x < 0) return -1;
      if (x > 0) return 1;
#endif
      return 0;
    }`;
    // In C both arms can be compiled, so the group branches; in C++ only the first arm can.
    expect(measureCode(code, { language: 'c' }).functions[0]?.cyclomaticComplexity).toBe(5);
    expect(measureCode(code, { language: 'cpp' }).functions[0]?.cyclomaticComplexity).toBe(2);
  });

  it.each(['c', 'cpp'])('measures guards that use the line of a macro invocation in %s', (language) => {
    const code = `#define HERE __LINE__
int check(int x) {
#if HERE == 3
      if (x < 0) return -1;
#endif
#line 100 "generated.h"
#if HERE == 100
      if (x > 0) return 1;
#endif
      return 0;
    }`;
    expect(measureCode(code, { language }).functions[0]).toMatchObject({ cyclomaticComplexity: 3, startLine: 2 });
  });

  it('uses one line number for a pasted integer and the rest of its guard', () => {
    const code = `#define JOIN_(a, b) a ## b
#define JOIN(a, b) JOIN_(a, b)
#line FIRST_LINE
int check(int x) {
#if __LINE__ == 100 && JOIN(1, __LINE__) == 2100
      if (x < 0) return -1;
#endif
      return 0;
    }`;
    expect(measureCode(code, { language: 'c' }).cyclomaticComplexity).toBe(1);
    // The `#if`, its `&&`, and the `if`.
    expect(measureCode(code.replace('2100', '1100'), { language: 'c' }).cyclomaticComplexity).toBe(4);
    const hex = code.replace('__LINE__ == 100 && JOIN(1, __LINE__) == 2100', 'JOIN(0x, __LINE__) == 0x123');
    expect(measureCode(hex, { language: 'c' }).cyclomaticComplexity).toBe(3);
    const high = hex.replace('JOIN(0x, __LINE__) == 0x123', '__LINE__ == 100 && JOIN(0x8000000000000, __LINE__) < 0');
    expect(measureCode(high, { language: 'c' }).cyclomaticComplexity).toBe(1);
  });

  it.each([
    ['c', 'wb'],
    ['cpp', 'z'],
  ] as const)('preserves the signedness of current integer suffixes in %s guards', (language, suffix) => {
    const source = `int f(int x) {
#if -1 < 1${suffix}
      if (x) return x;
#endif
      return 0;
    }`;
    expect(measureCode(source, { language }).cyclomaticComplexity).toBe(2);
    expect(measureCode(source.replace(`1${suffix}`, `1u${suffix}`), { language }).cyclomaticComplexity).toBe(1);
  });

  it('uses one configuration value for repeated scoped C++ attribute queries', () => {
    const source = `#define ATTR gnu::always_inline
int f(int x) {
#if __has_cpp_attribute(ATTR)
  if (x > 0) return 1;
#if !__has_cpp_attribute(gnu :: always_inline)
  if (x < 0) return 2;
#endif
#endif
  return 0;
}`;
    // No configuration compiles the inner arm, so only the outer `#if` and its `if` count.
    expect(measureCode(source, { language: 'cpp' }).cyclomaticComplexity).toBe(3);
  });

  it('keeps repeated external macro calls with token-fragment arguments consistent', () => {
    const source = `int f(int x) {
#if CHECK(VERSION, < 5)
  if (x > 0) return 1;
#if !CHECK(VERSION, < 5)
  if (x < 0) return 2;
#endif
#endif
  return 0;
}`;
    expect(measureCode(source, { language: 'cpp' }).cyclomaticComplexity).toBe(3);
  });

  it('uses the same header availability for an expanded stringified path and a literal', () => {
    const source = `#define QUOTE_(x) #x
#define QUOTE(x) QUOTE_(x)
#define HEADER foo.h
int f(int n) {
#if __has_include(QUOTE(HEADER))
  if (n > 0) return 1;
#if !__has_include("foo.h")
  if (n < 0) return 2;
#endif
#endif
  return 0;
}`;
    expect(measureCode(source, { language: 'cpp' }).cyclomaticComplexity).toBe(3);
    const optional = source
      .replace('#define HEADER foo.h', '#define PATH(opt) opt config.h\n#define EMPTY')
      .replace('QUOTE(HEADER)', 'QUOTE(platform/PATH(EMPTY))')
      .replace('"foo.h"', '"platform/config.h"');
    expect(measureCode(optional, { language: 'cpp' }).cyclomaticComplexity).toBe(3);
  });

  it('reads a C# symbol named defined as one symbol', () => {
    const code = `class A {
      int F(int x) {
#if defined
        if (x > 0) return 1;
#if !defined
        if (x < 0) return 2;
#endif
#endif
        return 0;
      }
    }`;
    expect(measureCode(code, { language: 'csharp' }).functions.map((f) => f.cyclomaticComplexity)).toEqual([3]);
  });

  it('rescans a macro name built from a configurable line number', () => {
    const code = `#define SWITCH_100(x) (x)
#define JOIN_(a, b) a ## b
#define JOIN(a, b) JOIN_(a, b)
#line FIRST_LINE
int check(int x) {
#if __LINE__ == 100 && JOIN(SWITCH_, __LINE__)(1)
      if (x) return 1;
#endif
      return 0;
    }`;
    expect(measureCode(code, { language: 'cpp' }).cyclomaticComplexity).toBe(4);
    expect(
      measureCode(code.replace('SWITCH_100(x) (x)', 'SWITCH_100(x) 0'), { language: 'cpp' }).cyclomaticComplexity
    ).toBe(1);
  });

  it('keeps macro-expanded conditions consistent inside a guarded C++ header', () => {
    const source = String.raw`#ifndef EXAMPLE_H
#define EXAMPLE_H
#define CODE(...) (0 __VA_OPT__(+ (__VA_ARGS__)))
int f(int x) {
#if MODE == CODE(U'\N{LATIN CAPITAL LETTER A}')
  if (x) return 1;
#if MODE != 65 && CODE() == 0
  if (x) return 2;
#endif
#endif
  return 0;
}
#endif`;
    expect(measureCode(source, { language: 'cpp' }).cyclomaticComplexity).toBe(3);
  });

  it('includes decisions after mutually exclusive C++ closing braces', () => {
    const guarded = [
      'int f(int x) {',
      '  if (x) {',
      '    x++;',
      '#ifdef FEATURE',
      '  } else { x--; }',
      '#else',
      '  } else { x *= 2; }',
      '#endif',
      '  while (x > 0) --x;',
      '  return x;',
      '}',
    ].join('\n');
    // The `if`, the `#ifdef`, and the `while`.
    expect(measureCode(guarded, { language: 'cpp' }).functions).toMatchObject([
      { name: 'f', cyclomaticComplexity: 4, endLine: 11 },
    ]);
  });

  it('counts the statements of every C# arm in the method whose headers share them', () => {
    const source = `class Example {
#if FAST
int Fast(int x) {
#else
int Slow(int x) {
#endif
#if FAST
x += 1;
#else
x *= 2;
x -= 3;
#endif
if (x > 0) return x;
return 0;
}
}`;
    const control = 'class Example {\n  int Fast(int x) { x += 1; x *= 2; x -= 3; if (x > 0) return x; return 0; }\n}';
    const [actual, expected] = [source, control].map((code) =>
      measureCode(code, { language: 'csharp' }).functions.map((fn) => [fn.name, fn.ncss])
    );
    expect(actual).toEqual(expected);
  });

  it('measures C# code containing directive-like text in an interpolated template', () => {
    const source = `class Example {
      string Template(int value) => @$"Value {value.ToString("G")}
#if example template
#endif
";
      int Size(int n) {
#if CHECK
        if (n < 0) return 0;
#endif
        return n;
      }
    }`;
    expect(
      measureCode(source, { language: 'csharp' }).functions.map((fn) => [fn.name, fn.cyclomaticComplexity])
    ).toEqual([
      ['Template', 1],
      ['Size', 3],
    ]);
  });

  it('retains statements from compatible C# conditional arms inside a method', () => {
    const body = 'class A { void Run() {\n#if FEATURE\nOne();\n#else\nTwo();\n#endif\n} }';
    expect(measureCode(body, { language: 'csharp' }).functions[0]?.ncss).toBe(3);
  });

  it('retains the return after a conditionally compiled C++ catch clause', () => {
    const code = [
      'int f() {',
      '#ifdef CHECK',
      'try {',
      '#endif',
      '  run();',
      '#ifdef CHECK',
      '} catch (...) { fail(); }',
      '#endif',
      '  return 1;',
      '}',
    ].join('\n');
    // The `catch` and both `#ifdef`s.
    expect(measureCode(code, { language: 'cpp' }).functions).toMatchObject([
      { name: 'f', cyclomaticComplexity: 4, endLine: 10 },
    ]);
  });

  it('counts a guarded C operand inside parentheses as part of the enclosing boolean run', () => {
    const code = [
      'int f(int a, int b, int c) {',
      '  if ((a',
      '#ifdef FEATURE',
      '    && b',
      '#endif',
      '  ) && c) return 1;',
      '  return 0;',
      '}',
    ].join('\n');
    // The `if` and its sequence of `&&` score 2, and the `#ifdef` in its condition scores 2.
    expect(measureCode(code, { language: 'c' }).functions).toMatchObject([
      { name: 'f', cyclomaticComplexity: 5, cognitiveComplexity: 4 },
    ]);
  });

  it('reports the logical name and physical range of a spliced C identifier', () => {
    const code = ['int mea\\', 'sure(void) { return 0; }'].join('\n');
    expect(measureCode(code, { language: 'c' }).functions).toMatchObject([
      { name: 'measure', startLine: 1, endLine: 2 },
    ]);
  });

  it('counts C# keyword operators (nameof, default) and Kotlin suffixed literals as Halstead tokens', () => {
    const code = [
      'class A',
      '{',
      '    string F(int o) { return nameof(o); }',
      '    int G() { return sizeof(int); }',
      '    string H() { return default(string); }',
      '    string I() { return default; }',
      '    int J(int a) { switch (a) { default: return 0; } }',
      '}',
    ].join('\n');
    // `default:` labels a switch section and is not an operator.
    expect(
      measureCode(code, { language: 'csharp' }).functions.map((fn) => [fn.name, fn.halstead.totalOperators])
    ).toEqual([
      ['F', 2],
      ['G', 2],
      ['H', 2],
      ['I', 2],
      ['J', 1],
    ]);
    // `1`, `1L`, and `1u` are three distinct operands (plus the function name).
    expect(measureCode('fun f() = 1 + 1L + 1u\n', { language: 'kotlin' }).functions[0]?.halstead.distinctOperands).toBe(
      4
    );
  });

  it('counts the same operands when a qualifier moves within a C typedef', () => {
    const source = readFixture('oss/x11-ega_video.h');
    const reordered = replacing(['unsigned volatile char', 'volatile unsigned char'])(source);
    expect(measureCode(source, { language: 'c' }).halstead.totalOperands).toBe(
      measureCode(reordered, { language: 'c' }).halstead.totalOperands
    );
  });

  it('counts the signedness and width of a C23 typedef as one type operand', () => {
    const source = readFixture('oss/freebsd-nvmecontrol.h');
    const singleWord = replacing(['unsigned _BitInt(128)', '__uint128_t'])(source);
    expect(measureCode(source, { language: 'c' }).halstead.totalOperands).toBe(
      measureCode(singleWord, { language: 'c' }).halstead.totalOperands
    );
  });

  it.each(['c', 'cpp'])('counts the stacked labels of an unbraced %s switch body as one branch', (language) => {
    const measure = (edit?: (code: string) => string): number[] => {
      const metrics = ossFunction('mpv-ao_coreaudio_utils.c', language, 'ca_formatid_is_compressed', edit);
      return [metrics.cyclomaticComplexity, metrics.nestingDepth];
    };
    expect(measure()).toEqual([2, 1]);
    expect(measure(replacing(["case 'IAC3':\n", 'default:\n']))).toEqual([1, 1]);
    expect(measure(replacing(['case  kAudioFormatAC3:\n        return', 'default:\n        return']))).toEqual([1, 1]);
  });

  it('keeps C size and sign keywords out of the name tokens used for clone matching', () => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture('oss/curl-openssl.c'), { language: 'c' });
    const keywords = tokens.filter((token) => token.text === 'unsigned' || token.text === 'long');
    expect(new Set(keywords.map((token) => token.isName))).toEqual(new Set([undefined]));
  });

  it('reads Kotlin shorthand interpolations and C# implicit accessor bindings as variables', () => {
    // `$x` is a read of the parameter, like `${x}`, also when the name is a soft keyword.
    expect(measureCode('fun f(x: String) = "$x"\n', { language: 'kotlin' }).functions[0]?.depDegree).toBe(1);
    expect(measureCode('fun f(x: String) = "${x}"\n', { language: 'kotlin' }).functions[0]?.depDegree).toBe(1);
    expect(measureCode('fun f(value: String) = "$value"\n', { language: 'kotlin' }).functions[0]?.depDegree).toBe(1);
    // A bound callable reference (`xs::isEmpty`) reads its receiver; an unbound one (`List::size`)
    // names a type with no definition to pair with.
    expect(
      measureCode('fun f(xs: List<String>) { consume(xs::isEmpty); consume(List::size) }\n', { language: 'kotlin' })
        .functions[0]?.depDegree
    ).toBe(1);
    expect(
      measureCode('fun f(value: List<String>) { consume(value::isEmpty) }\n', { language: 'kotlin' }).functions[0]
        ?.depDegree
    ).toBe(1);

    const csharp = [
      'class A',
      '{',
      '    event System.Action E { add { Use(value); } remove { Drop(value); } }',
      '    int this[params int[] xs] { get { return xs.Length; } }',
      '    int F() { return base.X + this.X; }',
      '}',
    ].join('\n');
    const metrics = measureCode(csharp, { language: 'csharp' });
    expect(metrics.functions.map((fn) => [fn.name, fn.depDegree])).toEqual([
      ['E.add', 1],
      ['E.remove', 1],
      ['this.get', 1],
      ['F', 0],
    ]);
    // `base` is an operand like `this`: `int`, `F`, `base`, `X`, `this`, `X`.
    expect(metrics.functions[3]?.halstead.totalOperands).toBe(6);
  });

  it('keeps anonymizing Rust enum variants despite the C# type-field rule', () => {
    // Bare `Alpha(a)` and `Beta(a)` are `tuple_struct_pattern`s with a plain identifier in their
    // `type` field (a qualified `Shape::Alpha` would hold a `scoped_identifier` instead), renamed
    // like any identifier (the pre-existing Rust behavior): the variant token is not a kept name,
    // and the pair is an exact clone even with near-miss matching disabled.
    const { tokens } = collectCrossFileDuplicationFileData(rustVariantClone('Alpha'), { language: 'rust' });
    expect(tokens.filter((token) => token.text === 'Alpha').map((token) => token.isName)).toEqual([
      undefined,
      undefined,
    ]);
    const pair = rustVariantClone('Alpha') + rustVariantClone('Beta');
    const exact = { minSimilarityPercent: 100, maxGapTokens: 0 };
    expect(measureCode(pair, { language: 'rust', duplication: exact }).duplication.duplicateBlockGroupCount).toBe(1);
  });

  it.each([
    ['typescript', 'vscode-1.85.0-uri.ts', 'with'],
    ['tsx', 'nextjs-14.0.4-image-component.tsx', 'ImagePreload'],
  ] as const)('keeps undefined verbatim in %s duplication tokens', (language, file, name) => {
    const source = readFixture(`oss/${file}`);
    const { tokens } = collectCrossFileDuplicationFileData(source, { language });
    const kinds = tokens.filter((token) => token.text === 'undefined').map((token) => token.kind);
    expect(new Set(kinds)).toEqual(new Set(['text']));

    const index = measureCode(source, { language }).functions.findIndex((fn) => fn.name === name);
    const renamed = source.replaceAll('undefined', 'otherValue');
    expect(collectFunctionTokenSequences(source, { language })[index]).not.toEqual(
      collectFunctionTokenSequences(renamed, { language })[index]
    );
  });

  it('keeps the keyword and variable distinct in C conditionals sharing a body', () => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture('oss/curl-multi.c'), { language: 'c' });
    const keywords = tokens.filter((token) => token.text === 'if');
    expect(new Set(keywords.map((token) => token.kind))).toEqual(new Set(['text']));
    expect(tokens.filter((token) => token.text === 'extrawait').map((token) => token.kind)).toEqual(['id', 'id', 'id']);
  });

  it('counts and anonymizes a C++ directive name inside a template argument', async () => {
    const code = readFixture('oss/fmt-base.h');
    const options = { language: 'cpp' } as const;
    const renamed = replacing(['#ifdef __cpp_char8_t', '#ifdef other'])(code);
    const [{ metrics, crossFileData }, control] = await Promise.all([
      defaultMeasurer.measureWithCrossFileDataAsync(code, options),
      defaultMeasurer.measureAsync(renamed, options),
    ]);
    expect(metrics.lines.total).toBeGreaterThan(0);
    expect(crossFileData.tokens.find((token) => token.text === '__cpp_char8_t')?.kind).toBe('id');
    expect(metrics.halstead.totalOperands).toBe(control.halstead.totalOperands);
  }, 60_000);

  it('counts Java module directives as individual statements', () => {
    expect(measureCode(readFixture('oss/gson-module-info.java'), { language: 'java' }).ncssCount).toBe(8);
  });

  it('counts a Go select receive once with its case', () => {
    expect(ossFunction('sync-semaphore.go', 'go', 'Acquire').ncss).toBe(43);
  });

  it('leaves a Go function under a computed map key unnamed', () => {
    expect(ossFunction('yaegi-typecheck.go', 'go', 217).name).toBeUndefined();
  });

  it('preserves Go package and type names in composite literals and allocations', () => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture('oss/gin-1.9.1-gin.go'), { language: 'go' });
    for (const [line, name] of [
      [35, 'net'],
      [233, 'Params'],
      [331, 'node'],
    ] as const) {
      expect(tokens.find((token) => token.startRow === line - 1 && token.text === name)?.kind).toBe('text');
    }
  });

  it.each([
    ['go-expvar.go', 375, 'runtime', 9],
    ['go-flag.go', 946, 'time', 20],
  ] as const)('keeps the package qualifier in the allocation type in %s', (file, line, qualifier, operands) => {
    const { metrics, crossFileData } = defaultMeasurer.measureWithCrossFileData(readFixture(`oss/${file}`), {
      language: 'go',
    });
    expect(metrics.functions.find((fn) => fn.startLine === line - 1)?.halstead.totalOperands).toBe(operands);
    expect(crossFileData.tokens.find((t) => t.startRow === line - 1 && t.text === qualifier)?.kind).toBe('text');
  });

  it('keeps a parenthesized Python wildcard irrefutable under as', () => {
    expect(ossFunction('koreo-prepare.py', 'python', 'prepare_resource_function').cyclomaticComplexity).toBe(27);
  });

  it('anonymizes a Kotlin bound callable receiver', () => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture('oss/elmslie-OperationsBuilder.kt'), {
      language: 'kotlin',
    });
    expect(tokens.find((token) => token.startRow === 10 && token.text === 'list')?.kind).toBe('id');
  });

  it('treats C# accessor names as keywords', () => {
    const { metrics, crossFileData } = defaultMeasurer.measureWithCrossFileData(
      readFixture('oss/foxtunes-RateLimiter.cs'),
      { language: 'csharp' }
    );
    expect(metrics.halstead.totalOperands).toBe(115);
    expect(crossFileData.tokens.find((token) => token.text === 'get')?.kind).toBe('text');
  });

  it('excludes Java interface declarations from duplicate statement runs', () => {
    const metrics = measureCode(readFixture('oss/guava-ReferenceEntry.java'), { language: 'java' });
    expect(metrics.duplication.duplicateLineCount).toBe(0);
  });

  it('keeps C# attribute targets out of the operands and variable names', () => {
    const { metrics, crossFileData } = defaultMeasurer.measureWithCrossFileData(
      readFixture('oss/efcore-ValueComparer.cs'),
      { language: 'csharp' }
    );
    expect(metrics.halstead.totalOperands).toBe(586);
    expect(crossFileData.tokens.find((t) => t.startRow === 265 && t.text === 'field')?.kind).toBe('text');
  });

  it('expands TypeScript shorthand properties spelled like contextual keywords', () => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture('oss/vue-collectionHandlers.ts'), {
      language: 'typescript',
    });
    const start = tokens.findIndex((t) => t.startRow === 193 && t.text === 'get');
    expect(tokens.slice(start, start + 3).map((t) => [t.text, t.kind])).toEqual([
      ['get', 'text'],
      [':', 'text'],
      ['get', 'id'],
    ]);
  });

  it('keeps Java array dimensions together in class literals', () => {
    const { duplication } = measureCode(readFixture('oss/spring-ObjectUtils.java'), { language: 'java' });
    expect(duplication.duplicateLineCount).toBe(125);
  });

  it('preserves the return type in a C# delegate declaration', () => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture('oss/newtonsoft-DynamicProxyMetaObject.cs'), {
      language: 'csharp',
    });
    expect(tokens.find((t) => t.startRow === 169 && t.text === 'DynamicMetaObject')?.kind).toBe('text');
  });

  it.each([
    ['json-JsonTextReader.Async.cs', 'csharp', 'async'],
    ['json-JsonTextReader.Async.cs', 'csharp', 'partial'],
    ['ruby-retryable.rb', 'ruby', 'retry'],
  ] as const)('excludes keywords from clone content names in %s (%s %s)', (file, language, keyword) => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture(`oss/${file}`), { language });
    const token = tokens.find((t) => t.text === keyword);
    expect(token?.kind).toBe('text');
    expect(token?.isName).toBeUndefined();
  });

  it('preserves a Java interface name in a qualified super call', () => {
    const { tokens } = collectCrossFileDuplicationFileData(
      readFixture('oss/websocket-SubProtocolWebSocketHandler.java'),
      { language: 'java' }
    );
    expect(tokens.find((t) => t.startRow === 252 && t.text === 'SmartLifecycle')?.kind).toBe('text');
  });

  it('counts each C# raw string as one operand', () => {
    const file = 'runtime-Emitter.cs';
    const name = 'EmitRangeAttribute';
    const strings = ossFunction(file, 'csharp', name);
    expect(strings.halstead.totalOperands).toBe(47);
  });

  it.each([
    ['roaring-bitset.h', 'roaring::api', 10],
    ['config-configreport.h', 'roaring::misc', 6],
    ['containers-bitset.h', 'roaring::internal', 17],
  ] as const)('keeps C++ namespace owners across separately guarded braces in %s', (file, owner, count) => {
    const { functions } = measureCode(readFixture(`oss/${file}`), { language: 'cpp' });
    expect(functions.map((fn) => fn.containerName)).toEqual(Array.from({ length: count }, () => owner));
  });

  it('keeps Go generic literal and call names distinct from variables', () => {
    const { metrics, crossFileData } = defaultMeasurer.measureWithCrossFileData(readFixture('oss/ssa-sparsemap.go'), {
      language: 'go',
    });
    expect(metrics.duplication.duplicateLineCount).toBe(0);
    expect(crossFileData.tokens.find((t) => t.startRow === 85 && t.text === 'newGenericSparseMap')?.kind).toBe('text');
  });

  it('excludes Go type arguments from variable reads', () => {
    expect(ossFunction('tools-immutable.go', 'go', 'MapOf').depDegree).toBe(1);
  });

  it('keeps guarded linkage braces out of clone content names', () => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture('oss/leveldb-c.h'), { language: 'c' });
    expect(tokens.filter((t) => t.text === '{' || t.text === '}').map((t) => t.isName)).toEqual([
      undefined,
      undefined,
      undefined,
      undefined,
    ]);
  });

  it('anonymizes Go parameters and loop variables named iota but preserves the constant', () => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture('oss/go-parser.go'), { language: 'go' });
    expect(tokens.filter((t) => t.text === 'iota').map((t) => t.kind)).toEqual(['text', 'id', 'id', 'id', 'id', 'id']);
  });

  it('counts reads of Go locals named true or false only after their initializers', () => {
    expect(ossFunction('aws-golang.go', 'go', 'injectGoSDK').depDegree).toBe(32);
    expect(ossFunction('backup-pod_webhook.go', 'go', 'Default').depDegree).toBe(129);
  });

  it('limits Go interface parameter bindings to their method signatures', () => {
    expect(ossFunction('tracker-tracker.go', 'go', 'NewFileTracker').halstead.totalOperands).toBe(66);
    const { tokens } = collectCrossFileDuplicationFileData(readFixture('oss/mapper-task_handler.go'), {
      language: 'go',
    });
    expect(tokens.find((t) => t.startRow === 29 && t.text === 'job')?.kind).toBe('text');
  });

  it('counts Go dispatch tables and their keys as variable reads', () => {
    expect(ossFunction('prometheus-info.go', 'go', 'combineWithInfoSeries').depDegree).toBe(139);
  });

  it.each([
    ['template-escape.go', 831, 'c'],
    ['pprof-proto.go', 271, 'b'],
  ] as const)('anonymizes Go selectors used as dispatch keys in %s', (file, line, receiver) => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture(`oss/${file}`), { language: 'go' });
    expect(tokens.find((t) => t.startRow === line - 1 && t.text === receiver)?.kind).toBe('id');
  });

  it('counts Go selector receivers in dispatch keys as operands', () => {
    expect(ossFunction('template-escape.go', 'go', 'contextAfterText').halstead.totalOperands).toBe(120);
  });

  it.each([
    ['caddy-matchers.go', 1661, 1662],
    ['response-staticresp.go', 420, 425],
    ['proxy-command.go', 290, 295],
  ] as const)('anonymizes Go locals named false in %s', (file, declaration, use) => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture(`oss/${file}`), { language: 'go' });
    for (const line of [declaration, use]) {
      expect(tokens.find((t) => t.startRow === line - 1 && t.text === 'false')?.kind).toBe('id');
    }
  });

  it('counts arguments passed to a Go package function declared after the call', () => {
    const { metrics, crossFileData } = defaultMeasurer.measureWithCrossFileData(readFixture('oss/webfront-make.go'), {
      language: 'go',
    });
    expect(metrics.functions.find((fn) => fn.name === 'Make')?.depDegree).toBe(7);
    expect(crossFileData.tokens.find((t) => t.startRow === 37 && t.text === 'method')?.kind).toBe('id');
  });

  it('treats arguments of a Go closure named make as values', () => {
    expect(ossFunction('orbital-open.go', 'go', 'Init').depDegree).toBe(64);
    const { tokens } = collectCrossFileDuplicationFileData(readFixture('oss/rx-subject.go'), { language: 'go' });
    expect(tokens.find((t) => t.startRow === 86 && t.text === 'age')?.kind).toBe('id');
  });

  it('matches repeated Go initializers that pass named constants to new', () => {
    const metrics = measureCode(readFixture('oss/otel-logsdata_to_logservice.go'), { language: 'go' });
    expect(metrics.duplication.duplicateLineCount).toBe(20);
  });

  it('counts Go type-switch variables passed to new as values', () => {
    expect(ossFunction('ory-page_token.go', 'go', 'MarshalJSON').depDegree).toBe(43);
  });

  it('counts Go pointer initializers as reads of the supplied value', () => {
    const { metrics, crossFileData } = defaultMeasurer.measureWithCrossFileData(
      readFixture('oss/controller-controller.go'),
      { language: 'go' }
    );
    expect(metrics.functions.find((fn) => fn.name === 'reconcileHandler')?.depDegree).toBe(49);
    expect(
      crossFileData.tokens
        .filter((t) => t.text === 'priority' && [486, 501, 505].includes(t.startRow))
        .map((t) => t.kind)
    ).toEqual(['id', 'id', 'id']);
  });

  it('excludes Go package qualifiers from variable reads when a declaration shadows the package', () => {
    const { functions } = measureCode(readFixture('oss/crypto-public_key.go'), { language: 'go' });
    expect(functions.find((fn) => fn.name === 'parseRSA')?.depDegree).toBe(19);
    expect(functions.find((fn) => fn.name === 'parseDSA')?.depDegree).toBe(26);
  });

  it('excludes Go pointer type arguments from dependency counts', () => {
    for (const name of ['scalar', 'nullableScalar']) {
      expect(ossFunction('clickhouse-builders.go', 'go', name).depDegree).toBe(2);
    }
  });

  it.each([
    ['pulumix-ptr.go', 34, 'typeOf'],
    ['modernize-maps.go', 283, 'is'],
  ] as const)('preserves Go generic calls with pointer types in %s', (file, line, callee) => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture(`oss/${file}`), { language: 'go' });
    expect(tokens.find((t) => t.startRow === line - 1 && t.text === callee)?.kind).toBe('text');
  });

  it('resolves alternative C++ namespace openings independently', () => {
    const { functions } = measureCode(readFixture('oss/tbb-tbb_assert_impl.h'), { language: 'cpp' });
    expect(functions.map((fn) => fn.containerName)).toEqual(['tbb', 'tbb', 'tbb::internal']);
  });

  it('applies guarded C++ namespace changes across branches without braces', () => {
    const { functions } = measureCode(readFixture('oss/dearxan-dearxan.h'), { language: 'cpp' });
    expect(functions.filter((fn) => fn.name).map((fn) => fn.containerName)).toEqual([
      ...Array.from({ length: 5 }, () => 'dearxan::DearxanResult'),
      'dearxan',
    ]);
  });

  it('does not carry unmatched C++ namespace openings past recovery errors', () => {
    expect(ossFunction('tbb-scheduler.h', 'cpp', 628).containerName).toBe('tbb::internal::generic_scheduler');
    const file = 'machine-msvc_ia32_common.h';
    expect(ossFunction(file, 'cpp', 233).containerName).toBe('tbb::internal::cpu_ctl_env');
    expect(ossFunction(file, 'cpp', 260).containerName).toBeUndefined();
  });

  it.each([
    ['absl-casts.h', 101, 'absl'],
    ['hash-raw_hash_set.h', 265, 'absl::container_internal'],
    ['crc-crc32_x86_arm_combined_simd.h', 235, 'absl::crc_internal'],
    ['statusor-statusor.h', 272, 'absl::StatusOr'],
    ['parallel-parallel_scan.h', 33, 'tbb::pre_scan_tag'],
    ['flow-_flow_graph_node_impl.h', 36, 'internal::function_input_queue'],
    ['glm-type_vec3.inl', 842, 'glm::vec'],
  ] as const)(
    'keeps the namespace through C++ error recovery in %s',
    (file, line, owner) => {
      expect(ossFunction(file, 'cpp', line).containerName).toBe(owner);
    },
    30_000
  );

  it('excludes the name of a local record accessor from Java variable reads', () => {
    expect(ossFunction('gson-Java17RecordTest.java', 'java', 'testAccessorIsCalled').depDegree).toBe(0);
  });

  it('counts standalone C++ macro calls without semicolons as statements', () => {
    expect(ossFunction('gmock-gmock.cc', 'cpp', 'InitGoogleMockImpl').ncss).toBe(17);
    expect(ossFunction('spdlog-logger-inl.h', 'cpp', 'sink_it_').ncss).toBe(8);
  });

  it('counts C++ macro statements inside conditional branches', () => {
    const metrics = measureCode(readFixture('oss/qtkeychain-libsecret.cpp'), { language: 'cpp' });
    expect(metrics.functions.find((fn) => fn.name === 'writePassword')?.ncss).toBe(21);
    expect(metrics.ncssCount).toBe(211);
  });

  it('keeps C++ functions after prefixed macro calls in xxHash', { timeout: 60_000 }, () => {
    const { functions } = measureCode(readFixture('oss/redis-xxhash.h'), { language: 'cpp' });
    expect(functions.map((fn) => fn.name)).toEqual(
      expect.arrayContaining([
        'XXH3_scrambleAcc_avx512',
        'XXH3_scrambleAcc_neon',
        'XXH3_scrambleAcc_vsx',
        'XXH3_scrambleAcc_lsx',
        'XXH3_scrambleAcc_lasx',
        'XXH3_scrambleAcc_rvv',
        'XXH3_scalarScrambleRound',
      ])
    );
  });

  it('counts calls to a parenthesized C callback that returns a pointer', () => {
    expect(ossFunction('jemalloc-inlines.h', 'c', 'imalloc_fastpath').depDegree).toBe(33);
  });

  it.each([
    ['openexr-ImfOutputPart.h', 17],
    ['torch-NodeCreationHooks.h', 14],
    ['torch-SavedTensorHooks.h', 25],
  ] as const)('counts C++ member declarations in %s without inventing a function', (file, statements) => {
    const metrics = measureCode(readFixture(`oss/${file}`), { language: 'cpp' });
    expect(metrics.functions).toEqual([]);
    expect(metrics.ncssCount).toBe(statements);
  });

  it('keeps an exported C++ struct with a nested enum out of the function list', () => {
    expect(measureCode(readFixture('oss/arrow-type_fwd.h'), { language: 'cpp' }).functions).toEqual([]);
  });

  it('excludes C++ member declarations in an exported class from duplicate blocks', () => {
    const metrics = measureCode(readFixture('oss/openexr-ImfChannelList.h'), { language: 'cpp' });
    expect(metrics.duplication.duplicateLineCount).toBe(0);
  });

  it('preserves C++ namespace names around visibility macros', () => {
    const { functions } = measureCode(readFixture('oss/gcc-charconv.h'), { language: 'cpp' });
    expect(functions.map((fn) => fn.containerName)).toEqual(['std::__detail', 'std::__detail']);
  });

  it.each([
    ['gcc-stl_pair.h', 323, 'std::pair'],
    ['gcc-stl_bvector.h', 774, 'std::vector'],
    ['gcc-debug-map.h', 97, 'std::__debug::map'],
    ['gcc-unique_ptr.h', 488, 'std::unique_ptr'],
    ['gcc-allocator.h', 166, 'std::allocator'],
    ['gcc-shared_ptr_base.h', 755, 'std::_Sp_counted_ptr_inplace'],
    ['gcc-tr1-shared_ptr.h', 329, 'std::tr1::__shared_count'],
    ['gcc-safe_iterator.h', 150, '__gnu_debug::_Safe_iterator'],
  ] as const)('retains the enclosing C++ class in %s', (file, line, owner) => {
    expect(ossFunction(file, 'cpp', line).containerName).toBe(owner);
  });

  it('retains the C++ bitwise operators after an annotated enum', () => {
    const { functions } = measureCode(readFixture('oss/gcc-ios_base.h'), { language: 'cpp' });
    expect(functions.filter((fn) => fn.startLine >= 84 && fn.startLine <= 99).map((fn) => fn.name)).toEqual([
      'operator&',
      'operator|',
      'operator^',
      'operator~',
    ]);
  });

  it.each([
    ['gcc-istream.tcc', 100, '_M_extract'],
    ['gcc-random.tcc', 2174, '__generate_impl'],
    ['gcc-sso_string_base.h', 439, '_M_construct'],
  ] as const)('recognizes C++ definitions around block macros in %s', (file, line, name) => {
    expect(ossFunction(file, 'cpp', line).name).toBe(name);
  });

  it('keeps doctest functions with qualified macro parameter types', { timeout: 60_000 }, () => {
    const { functions, lines } = measureCode(readFixture('oss/nlohmann-json-doctest.h'), { language: 'cpp' });
    expect(lines.total).toBeGreaterThan(0);
    const names = new Map(functions.map((fn) => [fn.startLine, fn.name]));
    expect([1073, 1106, 1142, 1354, 1702].map((line) => names.get(line))).toEqual([
      'convert',
      'toString',
      'toString',
      'stringifyBinaryExpr',
      'unary_assert',
    ]);
  });

  it('counts conditions inside a C macro argument', () => {
    expect(ossFunction('curl-lib1912.c', 'c', 'test')).toMatchObject({
      cyclomaticComplexity: 16,
      cognitiveComplexity: 32,
      ncss: 31,
    });
  });

  it('keeps built-in Rust type names verbatim among macro tokens', () => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture('oss/tokio-read_int.rs'), { language: 'rust' });
    const kinds = (text: string): Set<string> =>
      new Set(tokens.filter((token) => token.text === text).map((token) => token.kind));
    expect(kinds('u16')).toEqual(new Set(['text']));
    expect(kinds('ReadU16')).toEqual(new Set(['id']));
  });

  it('anonymizes the built-in type at the start of the Rust path i64::MAX', () => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture('oss/serde_json-number.rs'), {
      language: 'rust',
    });
    expect(tokens.find((token) => token.startRow === 83 && token.text === 'i64')?.kind).toBe('id');
  });

  it('takes the kinds of Rust macro fragments for keywords, not names', () => {
    const { tokens } = collectCrossFileDuplicationFileData(readFixture('oss/tokio-read_int.rs'), { language: 'rust' });
    const specifiers = tokens.filter((token) => token.startRow === 12 && token.text === 'ident');
    expect(specifiers.map((token) => [token.kind, token.isName])).toEqual([
      ['text', undefined],
      ['text', undefined],
    ]);
  });

  it('counts no dependencies on the built-in types among Rust macro tokens', () => {
    const file = 'zerovec-derive-varule.rs';
    expect(ossFunction(file, 'rust', 'derive_impl').depDegree).toBe(
      ossFunction(file, 'rust', 'derive_impl', (code) => code.replaceAll('usize', '_')).depDegree
    );
  });

  it('does not count the sign that makes a mapped TypeScript type required as an operator', () => {
    const code = readFixture('oss/type-fest-has-optional-keys.d.ts');
    const options = { language: 'typescript' } as const;
    expect(measureCode(code, options).halstead.totalOperators).toBe(
      measureCode(replacing([']-?: ', ']: '])(code), options).halstead.totalOperators
    );
  });

  it('does not count the module name of a Python future import as an operand', () => {
    const code = readFixture('oss/poetry-layout.py');
    const plain = replacing(['from __future__ import annotations\n', 'import annotations\n'])(code);
    expect(measureCode(code, { language: 'python' }).halstead.totalOperands).toBe(
      measureCode(plain, { language: 'python' }).halstead.totalOperands
    );
  });

  it('counts reads of a parenthesized Python loop variable', () => {
    expect(ossFunction('pywallet-WalletServer.py', 'python', 'flatten_tuple').depDegree).toBe(4);
  });

  it('counts no dependencies on the type names in the annotations of Python parameters', () => {
    const plain = replacing(
      ['project: str,', 'project,'],
      ['version: str = "0.1.0"', 'version="0.1.0"'],
      ['description: str = ""', 'description=""'],
      ['readme_format: str = "md"', 'readme_format="md"'],
      ['author: str | None = None', 'author=None'],
      ['license: str | None = None', 'license=None'],
      ['python: str | None = None', 'python=None'],
      ['        dependencies: Mapping[str, str | Mapping[str, Any]] | None = None', '        dependencies=None'],
      ['dev_dependencies: Mapping[str, str | Mapping[str, Any]] | None = None', 'dev_dependencies=None']
    );
    expect(ossFunction('poetry-layout.py', 'python', '__init__').depDegree).toBe(
      ossFunction('poetry-layout.py', 'python', '__init__', plain).depDegree
    );
  });

  it('keeps C# attribute names verbatim at member and assembly scope', () => {
    const code = '[assembly: Alpha("v")]\n[Beta]\nclass A { [Gamma] void F() { var delta = 1; } }\n';
    const { tokens } = collectCrossFileDuplicationFileData(code, { language: 'csharp' });
    const isName = (text: string): boolean | undefined => tokens.find((token) => token.text === text)?.isName;
    expect([isName('Alpha'), isName('Beta'), isName('Gamma'), isName('delta')]).toEqual([true, true, true, undefined]);
  });

  it('matches C# verbatim and ordinary string tables with equal values as clones', () => {
    const ordinaryPair = csharpStringTable('A', ordinaryString) + csharpStringTable('B', ordinaryString);
    const mixedPair = csharpStringTable('A', ordinaryString) + csharpStringTable('B', verbatimString);
    expect(measureCode(ordinaryPair, { language: 'csharp' }).duplication.duplicateBlockGroupCount).toBe(1);
    expect(measureCode(mixedPair, { language: 'csharp' }).duplication.duplicateBlockGroupCount).toBe(1);
  });

  it('charges C# pattern combinators like boolean operator sequences', () => {
    // if (+1) + `and` sequence (+1); `and ... or` is two sequences (+2).
    const code =
      'class A { bool F(object o) { if (o is > 0 and <= 10) return true; return o is < 500 and > 300 or 1; } }';
    expect(measureCode(code, { language: 'csharp' }).functions[0]?.cognitiveComplexity).toBe(4);
    // Parentheses keep one `and` sequence continuous, like `(a && b) && c`.
    const parenthesized = 'class A { bool F(object o) { return o is (> 0 and < 10) and < 100; } }';
    expect(measureCode(parenthesized, { language: 'csharp' }).functions[0]?.cognitiveComplexity).toBe(1);
  });

  it('follows the SonarSource model for Kotlin when, else-if chains, and labeled jumps', () => {
    // when (+1) + nested if (+2) + else (+1) per entry twice, else-if chain flat (+1 each).
    const when =
      'fun d(v: Any?): String = when (v) {\n  is Int -> {\n    if (v > 1) "big" else "small"\n  }\n  is String -> {\n    if (v.isBlank()) "blank" else "str"\n  }\n  else -> "other"\n}\n';
    expect(measureCode(when, { language: 'kotlin' }).functions[0]?.cognitiveComplexity).toBe(7);

    const chain = 'fun f(a: Int): Int {\n  if (a > 2) return 2 else if (a > 1) return 1 else return 0\n}\n';
    expect(measureCode(chain, { language: 'kotlin' }).functions[0]?.cognitiveComplexity).toBe(3);

    // for (+1) + nested for (+2) + nested if (+3) + break@outer (+1) = 7.
    const labeled =
      'fun f(xs: List<Int>) {\n  outer@ for (x in xs) {\n    for (y in xs) {\n      if (x == y) break@outer\n    }\n  }\n}\n';
    expect(measureCode(labeled, { language: 'kotlin' }).functions[0]?.cognitiveComplexity).toBe(7);
  });
});

function complexities(code: string, language: string): number[][] {
  const metrics = measureCode(code, { language });
  return [
    [metrics.cyclomaticComplexity, metrics.cognitiveComplexity, metrics.nestingDepth],
    ...metrics.functions.map((fn) => [fn.cyclomaticComplexity, fn.cognitiveComplexity, fn.nestingDepth]),
  ];
}

function inClass(code: string, language: string): string {
  return language === 'csharp' ? `class C {\n${code.replaceAll('int f(', 'int F(')}}\n` : code;
}

/** The file's cyclomatic and cognitive complexity after `edit`. */
function ossComplexities(file: string, language: string, edit = (code: string): string => code): [number, number] {
  const metrics = measureCode(edit(readFixture(`oss/${file}`)), { language });
  return [metrics.cyclomaticComplexity, metrics.cognitiveComplexity];
}

function ossFunction(
  file: string,
  language: string,
  nameOrStartLine: string | number,
  edit = (code: string): string => code
): ReturnType<typeof measureCode>['functions'][number] {
  const found = measureCode(edit(readFixture(`oss/${file}`)), { language }).functions.find((f) =>
    typeof nameOrStartLine === 'string' ? f.name === nameOrStartLine : f.startLine === nameOrStartLine
  );
  if (!found) throw new Error(`${file} has no function ${nameOrStartLine}`);
  return found;
}

/** Replaces each pair's first text, which the code must hold, with its second. */
function replacing(...pairs: [string, string][]): (code: string) => string {
  return (code) => {
    for (const [from, to] of pairs) {
      expect(code).toContain(from);
      code = code.replace(from, to);
    }
    return code;
  };
}

describe.concurrent('measureCode: curl-openssl.c', () => {
  const options = { language: 'c' } as const;
  let source: string;
  let original: CodeMetrics;

  beforeAll(async () => {
    source = readFixture('oss/curl-openssl.c');
    original = await defaultMeasurer.measureAsync(source, options);
  }, 60_000);

  it('counts each multiword C typedef type as one Halstead operand', async () => {
    const singleWord = replacing(
      ['typedef unsigned long sslerr_t;', 'typedef long sslerr_t;'],
      ['typedef unsigned long ctx_option_t;', 'typedef long ctx_option_t;']
    )(source);
    const edited = await defaultMeasurer.measureAsync(singleWord, options);
    expect(edited.halstead.totalOperands).toBe(original.halstead.totalOperands);
  }, 60_000);

  it('scores one sequence for a logical chain whose operators are in separate #ifdef arms', async () => {
    const split = replacing(['  if(ssl_ver\n#ifdef SSL3_RT_HEADER', '  if(ssl_ver && (1)\n#ifdef SSL3_RT_HEADER'])(
      source
    );
    const edited = await defaultMeasurer.measureAsync(split, options);
    expect(edited.cyclomaticComplexity).toBe(original.cyclomaticComplexity + 1);
    expect(edited.cognitiveComplexity).toBe(original.cognitiveComplexity);
  }, 60_000);

  it('scores one path for a case whose first statement is in #if arms', async () => {
    const comment =
      '      /* it will be handled later with the context options */\n  #if (OPENSSL_VERSION_NUMBER >= 0x10100000L)';
    const edited = await defaultMeasurer.measureAsync(replacing([comment, `      ;\n${comment}`])(source), options);
    const [before, after] = [original, edited].map(
      (metrics) => metrics.functions.find((fn) => fn.name === 'Curl_ossl_ctx_init')?.cyclomaticComplexity
    );
    expect(before).toBeDefined();
    expect(after).toBe(before);
  }, 60_000);
});

// C, C++, and C# files are measured as written: the code of every arm that some configuration
// compiles counts, and conditional groups inside function bodies count like the control flow
// they express.
describe('measureCode: conditional directives as written', () => {
  const heavy =
    'int f(int a, int b) {\n  if (a != 0) {\n    if (b != 0) {\n      return 1;\n    }\n  }\n  return 0;\n}\n';
  const light = 'int f(int a, int b) {\n  if (a != 0) {\n    return 1;\n  }\n  return 0;\n}\n';

  it.each(['c', 'cpp', 'csharp'])(
    'scores conditional groups in a function body like if statements in %s',
    (language) => {
      const code = `int f(int x) {
#if _WIN32
  if (x != 0) return 1;
#endif
#if __APPLE__
  if (x > 1) return 2;
#endif
#if __linux__
  if (x > 2) return 3;
#endif
  return 0;
}
`;
      // Each `#if` scores like an `if` (cognitive 1), and each `if` inside an arm nests one level deeper (2).
      expect(complexities(inClass(code, language), language)).toEqual([
        [7, 9, 2],
        [7, 9, 2],
      ]);
    }
  );

  it.each(['c', 'cpp', 'csharp'])('measures both versions of a function in %s', (language) => {
    const [open, otherwise] = language === 'csharp' ? ['#if A', '#else'] : ['#ifdef A', '#else'];
    const code = `${open}\n${inClass(heavy, language)}${otherwise}\n${inClass(light, language)}#endif\n`;
    const metrics = measureCode(code, { language });
    expect(metrics.functions.map((fn) => [fn.startLine, fn.cognitiveComplexity])).toMatchObject([
      [expect.any(Number), 3],
      [expect.any(Number), 1],
    ]);
    expect([metrics.cyclomaticComplexity, metrics.cognitiveComplexity, metrics.nestingDepth]).toEqual([5, 4, 2]);
  });

  it.each(['c', 'cpp', 'csharp'])(
    'adds nothing for a group whose arm every or no configuration compiles in %s',
    (language) => {
      const body = (guarded: string): string =>
        inClass(`int f(int x) {\n${guarded}  if (x > 2) return 3;\n  return 0;\n}\n`, language);
      const [never, always] = language === 'csharp' ? ['false', 'true'] : ['0', '1'];
      expect(complexities(body(`#if ${never}\n  if (x != 0) return 1;\n#endif\n`), language)).toEqual(
        complexities(body(''), language)
      );
      expect(complexities(body(`#if ${always}\n  if (x != 0) return 2;\n#endif\n`), language)).toEqual(
        complexities(body('  if (x != 0) return 2;\n'), language)
      );
    }
  );

  it.each(['c', 'cpp'])('scores #elif and #else like else if and else in %s', (language) => {
    // `#if`: 1 + 2 operators in 2 sequences; `#elif`: 1 + 1 operator; `#else`: cognitive 1.
    const code =
      'int f(int x) {\n#if defined(A) && defined(B) || C\n  x++;\n#elif D || E\n  x--;\n#else\n  x = 0;\n#endif\n  return x;\n}\n';
    expect(complexities(code, language)).toEqual([
      [6, 6, 1],
      [6, 6, 1],
    ]);
  });

  it.each(['c', 'cpp'])('adds nothing for conditional groups outside function bodies in %s', (language) => {
    const code = '#ifndef H\n#define H\n#if defined(A) && B\nint f(void) { return 0; }\n#endif\n#endif\n';
    expect(complexities(code, language)).toEqual([
      [1, 0, 0],
      [1, 0, 0],
    ]);
  });

  it('fails when the configurations exceed the work limit', () => {
    const code = Array.from(
      { length: 1800 },
      (_, i) => `#if (X / 3 == 0) && (X / 3 == ${i + 1})\nint x${i};\n#endif\n`
    ).join('');
    expect(() => measureCode(code, { language: 'c' })).toThrow(
      'preprocessor configuration analysis exceeded its work limit before covering every feasible configuration'
    );
  }, 30_000);

  it('scores one sequence for a logical chain whose first operand is in an #if arm', () => {
    // At lines 722-729, the `||` chain starts with an operand written only in an #ifndef arm.
    const [cyclomatic, cognitive] = ossComplexities('curl-http.c', 'c');
    expect(
      ossComplexities(
        'curl-http.c',
        'c',
        replacing(['    (conn->bits.httpproxy && conn->bits.proxy_user_passwd) ||\n', ''])
      )
    ).toEqual([cyclomatic - 2, cognitive - 1]);
  }, 60_000);

  it('scores one sequence for a logical chain with an operand in an #if arm', () => {
    // At lines 425-429, `|| flush == Z_TREES` is written only in an #if arm of the `||` chain.
    const [cyclomatic, cognitive] = ossComplexities('zstd-zstd_zlibwrapper.c', 'c');
    expect(ossComplexities('zstd-zstd_zlibwrapper.c', 'c', replacing(['        || flush == Z_TREES\n', '']))).toEqual([
      cyclomatic - 1,
      cognitive,
    ]);
  });

  it('nests an #if between an if branch and its else at the level of the if', () => {
    // At lines 140-145, `#if defined(HAVE_GSSAPI) || defined(USE_WINDOWS_SSPI)` wraps the `else` of an `if`.
    const [cyclomatic, cognitive] = ossComplexities('curl-vauth.c', 'c');
    expect(
      ossComplexities(
        'curl-vauth.c',
        'c',
        replacing(
          ['#if defined(HAVE_GSSAPI) || defined(USE_WINDOWS_SSPI)\n  else', '  else'],
          ['    valid = TRUE;\n#endif\n', '    valid = TRUE;\n']
        )
      )
    ).toEqual([cyclomatic - 2, cognitive - 2]);
  });

  it('nests an #if that guards an else-if link after its else at the level of the chain', () => {
    // At lines 244-249, `#if !defined(CURL_DISABLE_DIGEST_AUTH)` guards a link of an else-if chain
    // whose preceding `else` is written before the directive. The `#if` scores 1, and the `if` in
    // its arm, which starts the chain where no earlier link is compiled, nests one level deeper.
    const [cyclomatic, cognitive] = ossComplexities('curl-ldap.c', 'c');
    expect(
      ossComplexities(
        'curl-ldap.c',
        'c',
        replacing(
          ['  else\n#endif\n#if !defined(CURL_DISABLE_DIGEST_AUTH)\n', '  else\n#endif\n'],
          ['    method = LDAP_AUTH_DIGEST;\n  }\n  else\n#endif\n', '    method = LDAP_AUTH_DIGEST;\n  }\n  else\n']
        )
      )
    ).toEqual([cyclomatic - 1, cognitive - 2]);
  });

  it.each([
    ['z_deflateInit_', 263, 287],
    ['z_inflateInit2_', 626, 642],
  ] as const)('measures the complete C function %s with macro-wrapped parameters', (name, startLine, endLine) => {
    expect(ossFunction('zstd-zstd_zlibwrapper.c', 'c', name)).toMatchObject({ startLine, endLine, parameterCount: 4 });
  });

  it('nests code after #endif by the block it is in, not by the arm that opened the block', () => {
    // At line 1428, `if(pollrc < 0)` is inside the `if` that each arm of lines 1414-1418 opens, but outside both arms.
    const [, cognitive] = ossComplexities('curl-multi.c', 'c');
    expect(ossComplexities('curl-multi.c', 'c', replacing(['if(pollrc < 0) {', '{']))[1]).toBe(cognitive - 2);
  }, 60_000);

  it('omits cognitiveBlocks for functions merged across preprocessor configurations', () => {
    expect(ossFunction('curl-multi.c', 'c', 'multi_wait').cognitiveBlocks).toEqual([]);
  }, 60_000);

  it('nests a lambda that an #if arm holds whole as code without the directives', () => {
    // At lines 248-259, the lambda at line 251 is inside the #else arm with its body.
    const metrics = ossFunction('newtonsoft-json-TypeExtensions.cs', 'csharp', 251);
    const plain = ossFunction(
      'newtonsoft-json-TypeExtensions.cs',
      'csharp',
      251,
      replacing(
        ['#if PORTABLE\n            return type.GetMemberInternal(name, memberType, bindingFlags);\n#else\n', '\n\n\n'],
        ['            });\n#endif', '            });\n']
      )
    );
    expect([metrics.cognitiveComplexity, metrics.nestingDepth]).toEqual([
      plain.cognitiveComplexity,
      plain.nestingDepth,
    ]);
  }, 60_000);

  it('scores separate paths for cases that an #ifdef arm separates', () => {
    // At lines 1415-1420, `case 1:` ends an #ifdef arm, so `case 0:` and `case 1:` share a statement only without it.
    const [cyclomatic] = ossComplexities('freebsd-vm_reserv.c', 'c');
    expect(
      ossComplexities(
        'freebsd-vm_reserv.c',
        'c',
        replacing(['\tcase 0:\n#ifdef VM_SUBLEVEL_0_NPAGES\n', '\tcase 0:\n'], ['\tcase 1:\n#endif', '\tcase 1:'])
      )[0]
    ).toBe(cyclomatic - 1);
  }, 60_000);

  it('measures alternative headers and endings as separate functions without double-counting file cyclomatic complexity', async () => {
    const source = readFixture('oss/cpp-httplib-httplib.h');
    const edited = replacing(['s.size() > 7 && s.compare(0, 6, "bytes=") == 0', 's.size() > 7'])(source);
    const [metrics, control] = await Promise.all([
      defaultMeasurer.measureAsync(source, { language: 'cpp' }),
      defaultMeasurer.measureAsync(edited, { language: 'cpp' }),
    ]);
    const parsed = metrics.functions.filter((f) => f.name === 'parse_range_header');
    const controlParsed = control.functions.filter((f) => f.name === 'parse_range_header');
    expect(parsed).toHaveLength(2);
    // Removing the shared `&&` at line 4914 drops each variant by 1 path and the file total by exactly 1.
    expect(controlParsed.map((f) => f.cyclomaticComplexity)).toEqual(parsed.map((f) => f.cyclomaticComplexity - 1));
    expect(control.cyclomaticComplexity).toBe(metrics.cyclomaticComplexity - 1);
  }, 60_000);

  it('scores a group in the body of a constructor function-try-block', () => {
    // The constructor at line 376 is `PinnedArena(...) try : ... { ... } catch`, and its body holds the group.
    const guard = '#if defined(SYCL_EXT_ONEAPI_COPY_OPTIMIZE)\n    if (base != nullptr)';
    const written = ossFunction('strata-pinned.dp.cpp', 'cpp', 376);
    const control = ossFunction(
      'strata-pinned.dp.cpp',
      'cpp',
      376,
      replacing([guard, '#if 1\n    if (base != nullptr)'])
    );
    // The #if adds a path and a point, and nests its arm's two `if` statements and `catch` one level deeper.
    expect([written.cyclomaticComplexity, written.cognitiveComplexity]).toEqual([
      control.cyclomaticComplexity + 1,
      control.cognitiveComplexity + 4,
    ]);
  }, 60_000);

  it('scores an else once when an #ifdef arm continues it into an else if', () => {
    // At lines 2979-3000, `else` is followed by `#ifdef FEAT_FOLDING`, an `if ... else` chain, and `#endif`.
    const control = ossFunction(
      'vim-edit.c',
      'c',
      'cursor_up_inner',
      replacing(
        ['    else\n#ifdef FEAT_FOLDING\n\tif (hasAnyFolding(wp))\n', '    else\n\n\tif (hasAnyFolding(wp))\n'],
        ['    }\n    else\n#endif\n\tlnum -= n;', '    }\n    else\n\n\tlnum -= n;']
      )
    );
    // The #ifdef adds one point, and each of the four constructs in its arm one level of nesting.
    expect(ossFunction('vim-edit.c', 'c', 'cursor_up_inner').cognitiveComplexity).toBe(control.cognitiveComplexity + 5);
  }, 60_000);

  it('counts the statements of an else-if link that starts and ends in an #if arm as without the directives', () => {
    const file = 'nginx-ngx_stream_access_module.c';
    const plain = replacing(
      ['#if (NGX_HAVE_UNIX_DOMAIN)\n    } else if (value[1].len == 5', '    } else if (value[1].len == 5'],
      ['        cidr.family = AF_UNIX;\n#endif\n', '        cidr.family = AF_UNIX;\n']
    );
    expect(ossFunction(file, 'c', 'ngx_stream_access_rule').ncss).toBe(
      ossFunction(file, 'c', 'ngx_stream_access_rule', plain).ncss
    );
  });

  it('nests a lambda whose header is in #if arms by its body', () => {
    // At lines 37-41, each arm holds a header of the lambda whose body follows the #endif.
    expect(ossFunction('foxtunes-RateLimiter.cs', 'csharp', 38).nestingDepth).toBe(
      ossFunction(
        'foxtunes-RateLimiter.cs',
        'csharp',
        38,
        replacing([
          '#if NET40\r\n            var task = TaskEx.Run(async () =>\r\n#else\r\n            var task = Task.Run(async () =>\r\n#endif\r\n',
          '\r\n            var task = Task.Run(async () =>\r\n\r\n\r\n\r\n',
        ])
      ).nestingDepth
    );
  }, 60_000);

  it('scores a group in a braceless if body the same whether its arm starts with a #define', () => {
    // At lines 47-55, the `#if` is the body of `if(protocol == IPPROTO_TCP)`, and its first arm opens with a nested `#ifndef` and `#define`.
    expect(ossComplexities('curl-tool_cb_soc.c', 'c', replacing(['#  define IPPROTO_MPTCP 262\n', '']))).toEqual(
      ossComplexities('curl-tool_cb_soc.c', 'c')
    );
  });

  it('measures the same whether a #define continues onto the next line', () => {
    // At lines 54-55, the replacement list holds an identifier with an `R` and string literals, but no raw string literal.
    expect(
      ossComplexities('curl-upload-pausing.c', 'c', replacing(['"-%" \\\n                                  ', '"-%"']))
    ).toEqual(ossComplexities('curl-upload-pausing.c', 'c'));
  });

  it('scores a group in a lambda that a member initializer list holds', () => {
    // At lines 49-56, the #ifdef group is in the lambda that initializes `m_socket_provider`, outside the constructor's body.
    const [cyclomatic, cognitive] = ossComplexities('realm-core-sync_client.hpp', 'cpp');
    expect(
      ossComplexities(
        'realm-core-sync_client.hpp',
        'cpp',
        replacing(
          ['#ifdef __EMSCRIPTEN__\n            return std::make_shared<EmscriptenSocketProvider>();\n#else\n', ''],
          ['#endif\n        }())', '        }())']
        )
      )
    ).toEqual([cyclomatic - 1, cognitive - 3]);
  });

  it('scores the logical operator in a C# #elif condition inside a method', () => {
    const [cyclomatic, cognitive] = ossComplexities('newtonsoft-json-DefaultSerializationBinder.cs', 'csharp');
    expect(
      ossComplexities(
        'newtonsoft-json-DefaultSerializationBinder.cs',
        'csharp',
        replacing(['#elif DOTNET || PORTABLE', '#elif DOTNET'])
      )
    ).toEqual([cyclomatic - 1, cognitive - 1]);
  });

  it('counts a C# method whose expression body differs per #if arm as one method', () => {
    expect(measureCode(readFixture('oss/polly-KeyHelper.cs'), { language: 'csharp' }).functions).toHaveLength(1);
  });

  it.concurrent.each([
    ['nlohmann-json-hedley.hpp', 'cpp'],
    ['nlohmann-json-json.hpp', 'cpp'],
    ['nlohmann-json-json_v3_10_5.hpp', 'cpp'],
    ['fmt-gtest.h', 'cpp'],
    ['sdl-SDL_endian.h', 'c'],
    ['llama-cpp-xxhash.h', 'c'],
    ['glib-gversionmacros.h.in', 'c'],
    ['sqlite-sqliteInt.h', 'c'],
  ] as const)(
    'measures compiler-detection-heavy OSS header %s within the work limit',
    async (fixture, language) => {
      const metrics = await defaultMeasurer.measureAsync(readFixture(`oss/${fixture}`), { language });
      expect(metrics.lines.total).toBeGreaterThan(0);
    },
    120_000
  );

  it('excludes #error-only #else arms when independent components exist', () => {
    expect(ossComplexities('curl-nonblock.c', 'c')).toEqual([13, 20]);
  });

  it('handles deeply chained and exponential conditional macros without crashing or stalling', () => {
    const terms = Array.from({ length: 900 }, () => '1').join('+');
    const deepLines = ['#ifdef C0', `#define M0 (${terms})`, '#endif'];
    for (let i = 1; i < 10; i += 1) {
      deepLines.push(`#ifdef C${i}`, `#define M${i} (M${i - 1}+${terms})`, '#endif');
    }
    deepLines.push('#if M9 > 0', 'int f() { return 1; }', '#endif');

    const dagLines = ['#ifdef C0', '#define M0 1', '#endif'];
    for (let i = 1; i <= 25; i += 1) {
      dagLines.push(`#ifdef C${i}`, `#define M${i} (M${i - 1}+M${i - 1})`, '#endif');
    }
    dagLines.push('#if M25 > 0', 'int f() { return 1; }', '#endif');

    const elifs = [
      '#if defined(X0)',
      ...Array.from({ length: 8000 }, (_, i) => `#elif defined(X${i + 1})`),
      'int x;',
      '#endif\n',
    ].join('\n');
    const defines = [
      ...Array.from({ length: 8000 }, (_, i) => `#if defined(X${i})\n#define M 1\n#endif`),
      '#if M',
      'int x;',
      '#endif\n',
    ].join('\n');
    const nested = [
      ...Array.from({ length: 10_000 }, (_, i) => `#if defined(X${i})`),
      '#error boom',
      ...Array.from({ length: 10_000 }, () => '#endif'),
    ].join('\n');
    const macroChain = [
      '#ifdef X0\n#define M0 1\n#endif',
      ...Array.from({ length: 8000 }, (_, i) => `#if M${i}\n#define M${i + 1} 1\n#endif`),
      '#if M8000\nint x;\n#endif\n',
    ].join('\n');
    const definedChain = [
      '#ifdef X0\n#define M0 1\n#endif',
      ...Array.from({ length: 8000 }, (_, i) => `#if defined(M${i})\n#define M${i + 1} 1\n#endif`),
      '#if defined(M8000)\nint x;\n#endif\n',
    ].join('\n');
    const nestedDefines =
      '#if 1\n'.repeat(600) +
      Array.from({ length: 12_000 }, (_, i) => `#define LOCAL_${i} 1\n`).join('') +
      '#endif\n'.repeat(600) +
      'int f(void) { return 0; }\n';
    const nestedWriteInvalidatesCollapse = [
      '#if A',
      '#define M 0',
      '#if B',
      '#define M 1',
      '#endif',
      '#else',
      '#define M 2',
      '#endif',
      '#if M == 1',
      'int f(void) { return 1; }',
      '#endif\n',
    ].join('\n');

    // Run in a subprocess with a parent-enforced deadline because a synchronous native hang
    // would block Vitest's in-worker timer.
    const repoRoot = path.join(import.meta.dirname, '..', '..');
    const runner = `
      import { readFileSync } from 'node:fs';
      import { measureCode } from './src/index.ts';
      const payload = JSON.parse(readFileSync(0, 'utf8'));
      for (const { source, expectedCount } of payload.expected) {
        const count = measureCode(source, { language: 'c' }).functions.length;
        if (count !== expectedCount) {
          throw new Error(\`Expected \${expectedCount} functions, got \${count}\`);
        }
      }
      for (const source of payload.bounded) {
        try {
          measureCode(source, { language: 'c' });
        } catch (error) {
          if (!(error instanceof Error)) {
            throw new Error(\`Expected Error, got \${String(error)}\`);
          }
        }
      }
    `;
    const payload = {
      expected: [
        { source: `${deepLines.join('\n')}\n`, expectedCount: 1 },
        { source: `${dagLines.join('\n')}\n`, expectedCount: 1 },
        { source: nestedDefines, expectedCount: 1 },
        { source: nestedWriteInvalidatesCollapse, expectedCount: 1 },
        { source: '#ifdef A\nint f() { return 0; }\n#endif\n', expectedCount: 1 },
      ],
      bounded: [elifs, defines, `${nested}\n`, macroChain, definedChain],
    };
    const result = spawnSync('bun', ['-e', runner], {
      cwd: repoRoot,
      encoding: 'utf8',
      input: JSON.stringify(payload),
      timeout: 30_000,
    });
    expect(result.error).toBeUndefined();
    expect(result.signal).toBeNull();
    expect(result.status, result.stderr).toBe(0);
  }, 45_000);
});

describe('measureCode: within-file duplication', () => {
  // summarizeOrders and summarizeRefunds are structurally identical with consistently renamed
  // identifiers (orders/refunds, order/refund). The detector anonymizes identifiers by first
  // occurrence, so the copies match despite the renames.
  it('detects consistently renamed copy-paste blocks', () => {
    const metrics = measureCode(readFixture('duplicateBlocks.js'), { language: 'javascript' });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(1);
    expect(metrics.duplication.duplicateBlockCount).toBe(1);
    expect(metrics.duplication.duplicateBlockGroups).toEqual([
      [
        { startLine: 1, endLine: 12, lineNumbers: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], tokenCount: 73 },
        { startLine: 14, endLine: 25, lineNumbers: [14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25], tokenCount: 73 },
      ],
    ]);
    expect(metrics.duplication.duplicationRatio).toBe(1);
    expect(metrics.duplication.maxDuplicateBlockSize).toBeGreaterThanOrEqual(40);
  });

  it('reports no duplication for a file without repeated regions', () => {
    const metrics = measureCode(readFixture('callGraph.js'), { language: 'javascript' });

    expect(metrics.duplication.duplicateBlockCount).toBe(0);
    expect(metrics.duplication.duplicateBlockGroups).toEqual([]);
    expect(metrics.duplication.duplicationRatio).toBe(0);
  });
});

describe('measureCode: function naming', () => {
  it('names functions bound to variables and wrapped React components', () => {
    const metrics = measureCode(
      'const plain = (x) => x + 1;\nconst Wrapped = memo(() => {\n  return render();\n});\n',
      { language: 'javascript' }
    );
    expect(metrics.functions.map((fn) => fn.name)).toEqual(['plain', 'Wrapped']);
  });
});

describe('measureCode: options and edge cases', () => {
  it('supports built-in language aliases', () => {
    const cases = [
      { alias: 'js', code: 'function run() { return 1; }', expectedLanguage: 'javascript' },
      { alias: 'ts', code: 'export function run(): number { return 1; }', expectedLanguage: 'typescript' },
      { alias: 'py', code: 'def run():\n    return 1', expectedLanguage: 'python' },
      { alias: 'rs', code: 'fn run() -> i32 { 1 }', expectedLanguage: 'rust' },
      { alias: 'rb', code: 'def run\n  1\nend', expectedLanguage: 'ruby' },
      { alias: 'cs', code: 'class A { int Run() { return 1; } }', expectedLanguage: 'csharp' },
      { alias: 'kt', code: 'fun run() = 1', expectedLanguage: 'kotlin' },
    ];

    for (const { alias, code, expectedLanguage } of cases) {
      expect(measureCode(code, { language: alias }).language).toBe(expectedLanguage);
    }
  });

  it('includes the syntax tree only when requested', () => {
    const code = 'function run() { return 1; }';

    expect(measureCode(code, { language: 'javascript' }).syntaxTree).toBeUndefined();
    expect(measureCode(code, { language: 'javascript', includeSyntaxTree: true }).syntaxTree).toContain(
      'function_declaration'
    );
  });

  it('returns zero source metrics for empty code', () => {
    const metrics = measureCode('', { language: 'javascript' });

    expect(metrics.lines).toEqual({
      total: 0,
      code: 0,
      comment: 0,
      blank: 0,
    });
    expect(metrics.functions).toEqual([]);
    expect(metrics.maxCognitiveComplexity).toBe(0);
    expect(metrics.halstead.length).toBe(0);
  });

  it('throws for unsupported languages', () => {
    expect(() => measureCode('main = putStrLn "hello"', { language: 'haskell' })).toThrow(
      'Unsupported language: haskell'
    );
  });

  it('lists built-in languages', () => {
    expect(supportedLanguages).toEqual([
      'javascript',
      'jsx',
      'typescript',
      'tsx',
      'python',
      'go',
      'rust',
      'java',
      'ruby',
      'c',
      'cpp',
      'csharp',
      'kotlin',
    ]);
  });
});

describe('per-function Halstead and DepDegree', () => {
  const tsCode = `export function total(items: number[]): number {
  let sum = 0;
  for (const item of items) {
    sum += item;
  }
  return sum;
}
`;

  it('measures the function subtree, matching the file-level Halstead for a single-function file', () => {
    const metrics = measureCode(tsCode, { language: 'typescript' });
    expect(metrics.functions[0]?.halstead).toStrictEqual(metrics.halstead);
    expect(metrics.functions[0]?.halstead.vocabulary).toBe(9);
    expect(metrics.functions[0]?.halstead.length).toBe(14);
  });

  it('counts def-use pairs: parameters and declarations define, later reads pair up', () => {
    // Defs: items (parameter), sum (`let sum = 0`), item (for-of binding).
    // Uses with a preceding def: items, sum (compound assignment reads it), item, sum (return).
    expect(measureCode(tsCode, { language: 'typescript' }).functions[0]?.depDegree).toBe(4);
  });

  it('does not pair reads that precede the definition', () => {
    // `y` is read before `const y = x` defines it: only x (in the initializer), y and x (in the
    // return) have a preceding definition.
    const code = 'function g(x) { y; const y = x; return y + x; }';
    expect(measureCode(code, { language: 'javascript' }).functions[0]?.depDegree).toBe(3);
  });

  it('recognizes annotated definitions and loop bindings across languages', () => {
    // Semantically identical code: defs items/factor (parameters), total_sum, item (loop binding),
    // scaled (annotated assignment); uses items, total_sum (+=), item, factor, total_sum, scaled,
    // total_sum -> 7 pairs in each language.
    const python =
      'def total(items, factor):\n' +
      '    total_sum = 0\n' +
      '    for item in items:\n' +
      '        total_sum += item * factor\n' +
      '    scaled: int = total_sum * 2\n' +
      '    return scaled + total_sum\n';
    expect(measureCode(python, { language: 'python' }).functions[0]?.depDegree).toBe(7);

    const go =
      'package main\n' +
      'func total(items []int, factor int) int {\n' +
      '\tsum := 0\n' +
      '\tfor _, item := range items {\n' +
      '\t\tsum += item * factor\n' +
      '\t}\n' +
      '\tvar scaled int = sum * 2\n' +
      '\treturn scaled + sum\n' +
      '}\n';
    expect(measureCode(go, { language: 'go' }).functions[0]?.depDegree).toBe(7);

    const rust =
      'fn total(items: &[i64], factor: i64) -> i64 {\n' +
      '    let mut sum: i64 = 0;\n' +
      '    for item in items {\n' +
      '        sum += item * factor;\n' +
      '    }\n' +
      '    let scaled = sum * 2;\n' +
      '    scaled + sum\n' +
      '}\n';
    expect(measureCode(rust, { language: 'rust' }).functions[0]?.depDegree).toBe(7);
  });
});
