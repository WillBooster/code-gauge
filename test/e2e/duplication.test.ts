import { readFileSync } from 'node:fs';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import {
  type CountedOccurrence,
  countRedundantFragments,
  mergeAdjacentGroups,
  type Token,
  type TokenRange,
} from '../../src/duplication.js';
import {
  collectCrossFileDuplicationFileData,
  type CrossFileDuplicationMetrics,
  type DuplicationOptions,
  type LanguageName,
  measureCode,
  measureCrossFileDuplication,
} from '../../src/index.js';
import { fixturesDir } from './fixtureCorpus.js';

// End-to-end coverage of the duplication detector across every supported language, plus the
// detector's semantic guarantees: rename tolerance, the literal-density (data-table) guard, gapped
// (Type-3) clone merging, near-miss (Type-3) similarity matching, detection options, and
// cross-file clone detection. The per-language
// fixtures double as regression guards for the language-specific node-type catalogs in
// duplication.ts: a grammar update or catalog omission that stops tokenizing a language correctly
// surfaces here as a missed (or spurious) clone.

interface FixtureExpectation {
  file: string;
  language: LanguageName;
  /** Renamed logic clone pairs (and the JSX markup pair for jsx/tsx); data tables excluded. */
  groupCount: number;
}

const fixtureExpectations: FixtureExpectation[] = [
  { file: 'clones.c', language: 'c', groupCount: 1 },
  { file: 'clones.cpp', language: 'cpp', groupCount: 1 },
  { file: 'clones.cs', language: 'csharp', groupCount: 1 },
  { file: 'clones.go', language: 'go', groupCount: 1 },
  { file: 'clones.java', language: 'java', groupCount: 1 },
  { file: 'clones.js', language: 'javascript', groupCount: 1 },
  { file: 'clones.jsx', language: 'jsx', groupCount: 2 },
  { file: 'clones.kt', language: 'kotlin', groupCount: 1 },
  { file: 'clones.py', language: 'python', groupCount: 1 },
  { file: 'clones.rb', language: 'ruby', groupCount: 1 },
  { file: 'clones.rs', language: 'rust', groupCount: 1 },
  { file: 'clones.ts', language: 'typescript', groupCount: 1 },
  { file: 'clones.tsx', language: 'tsx', groupCount: 2 },
];

function readDuplicationFixture(file: string): string {
  return readFileSync(path.join(fixturesDir, 'duplication', file), 'utf8');
}

describe('duplication: per-language clone detection', () => {
  for (const { file, language, groupCount } of fixtureExpectations) {
    it(`detects renamed clones and excludes data tables in ${language}`, () => {
      const metrics = measureCode(readDuplicationFixture(file), { language });

      // Each fixture contains consistently renamed copy-paste pairs (detected) and, in most
      // languages, two same-shape data tables with different literal values (not detected).
      expect(metrics.duplication.duplicateBlockGroupCount).toBe(groupCount);
      expect(metrics.duplication.duplicateBlockCount).toBe(groupCount);
      for (const group of metrics.duplication.duplicateBlockGroups) {
        expect(group.length).toBe(2);
      }
      expect(metrics.duplication.maxDuplicateBlockSize).toBeGreaterThanOrEqual(40);
      expect(metrics.duplication.duplicationRatio).toBeGreaterThan(0);
      expect(metrics.duplication.duplicationRatio).toBeLessThanOrEqual(1);
    });
  }

  it.each([
    ['} else {\nBODY\n} }', '} } else {\nBODY\n}', ''],
    ['BODY', '} else {\nBODY', '} }'],
  ])('detects copied C# statements across alternative scope boundaries', (left, right, suffix) => {
    const body = `x += 1;
x *= 2;
x -= 3;
x /= 4;
x += 5;
x *= 6;`;
    const code = `class Example {
  int F(int x) {
    if (x > 0) {
      if (x > 1) {
#if FEATURE
${left.replace('BODY', body)}
#else
${right.replace('BODY', body)}
#endif
${suffix}
    return x;
  }
}`;
    const metrics = measureCode(code, { language: 'csharp', duplication: { minTokens: 10 } });
    expect(metrics.duplication.duplicateLineCount).toBeGreaterThanOrEqual(12);
    const oneCopy = measureCode(code.replaceAll(right.replace('BODY', body), right.replace('BODY', '')), {
      language: 'csharp',
    });
    expect(metrics.ncssCount - oneCopy.ncssCount).toBe(6);
    expect(metrics.functions[0]!.halstead.totalOperands - oneCopy.functions[0]!.halstead.totalOperands).toBe(12);
  });

  it('detects a statement run copied between C++ try blocks split across preprocessor conditionals, without their guards', () => {
    const run = `    auto a = read(x);
    auto b = scale(a, x);
    a += clamp(b, x);
    b = write(b, a);
    a = finalize(b, x);
    use(a + b);
`;
    const guarded = (name: string, guard: string, middle: string): string => `int ${name}(int x) {
#if ${guard}
  try {
#endif
${run}    ${middle}
${run}#if ${guard}
  } catch (...) {
    return -1;
  }
#endif
  return 0;
}
`;
    const code = guarded('f', 'EXCEPTIONS', 'x += 1;') + guarded('g', 'RECOVERY', 'recover(x);');
    const metrics = measureCode(code, {
      language: 'cpp',
      duplication: { minTokens: 40, maxGapTokens: 0, minSimilarityPercent: 100 },
    });

    expect(metrics.duplication.duplicateLineNumbers).toEqual(
      [5, 12, 29, 36].flatMap((start) => [start, start + 1, start + 2, start + 3, start + 4, start + 5])
    );
  });
});

const jsClonePair = readFileSync(path.join(fixturesDir, 'duplication', 'clones.js'), 'utf8');

function expectNestedThirdCopy(extra: (name: string) => string): void {
  const metrics = measureCrossFileDuplication([
    {
      file: 'a.js',
      ...collectCrossFileDuplicationFileData(midpointClone('alpha') + extra('alphaExtra'), {
        language: 'javascript',
      }),
    },
    {
      file: 'b.js',
      ...collectCrossFileDuplicationFileData(midpointClone('beta') + extra('betaExtra'), { language: 'javascript' }),
    },
    {
      file: 'c.js',
      ...collectCrossFileDuplicationFileData(`export const k = 1;\n${midpointClone('gamma')}`, {
        language: 'javascript',
      }),
    },
  ]);

  expect(metrics.groups.map((group) => group.files)).toEqual([
    ['a.js', 'b.js'],
    ['a.js', 'b.js', 'c.js'],
  ]);
  expect(metrics.duplicateBlockCount).toBe(2);
  expect(metrics.duplicateBlockGroupCountByFile).toEqual({ 'a.js': 2, 'b.js': 2, 'c.js': 1 });
}

function familyClone(name: string, middleStatement: string): string {
  return logicClone(name, middleStatement).replace(
    '  return total',
    '  const ratio = count === 0 ? 0 : total / count;\n  notify(items.length, ratio, Math.max(big, small));\n  return total'
  );
}

function memberClone(name: string, member: string): string {
  return logicClone(name, `console.log("midpoint", total.${member});`);
}

function midpointClone(name: string): string {
  return logicClone(name, 'console.log("midpoint", total);');
}

function overlappingRun(edited: boolean): string {
  return embeddedRun('items', 'items')
    .slice(1)
    .replace('second > first', edited ? 'second > first + 1' : 'second > first');
}

function logicClone(name: string, middleStatement: string): string {
  return `
function ${name}(items) {
  let total = 0;
  let count = 0;
  for (const item of items) {
    if (item.status === 'paid') {
      total = total + item.amount;
      count = count + 1;
    }
  }
  ${middleStatement}
  let big = 0;
  let small = 0;
  for (const item of items) {
    if (item.amount > 100) {
      big = big + 1;
    } else {
      small = small + 1;
    }
  }
  return total + count + big - small;
}
`;
}

describe('duplication: gapped (Type-3) clones', () => {
  const gapped =
    logicClone('alpha', 'console.log("midpoint", total);') + logicClone('beta', 'console.warn("midpoint", total);');
  // Near-miss detection would list the two functions as whole copies whatever the gap merging does.
  const exactOnly = { minSimilarityPercent: 100 };

  it('merges the exact halves around a small edit into one clone group', () => {
    const metrics = measureCode(gapped, { language: 'javascript', duplication: exactOnly });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(1);
    // Each matched fragment still counts: merging consolidates the grouping, not the counting.
    expect(metrics.duplication.duplicateBlockCount).toBe(2);
    const group = metrics.duplication.duplicateBlockGroups[0] ?? [];
    // Each merged occurrence spans a whole function body, gap included.
    expect(group.length).toBe(2);
    expect((group[0]?.endLine ?? 0) - (group[0]?.startLine ?? 0)).toBeGreaterThan(15);
  });

  it('reports the halves separately when merging is disabled', () => {
    const metrics = measureCode(gapped, {
      language: 'javascript',
      duplication: { ...exactOnly, maxGapTokens: 0 },
    });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(2);
  });

  it('does not count the differing gap statement as duplicated lines', () => {
    const merged = measureCode(gapped, { language: 'javascript', duplication: exactOnly });
    const split = measureCode(gapped, { language: 'javascript', duplication: { ...exactOnly, maxGapTokens: 0 } });

    // Merging reassembles the same matched content; the edited line stays uncounted.
    expect(merged.duplication.duplicateLineCount).toBe(split.duplication.duplicateLineCount);
  });
});

const prefixHalf = `
  let total = 0;
  let count = 0;
  for (const item of items) {
    if (item.status === 'paid') {
      total = total + item.amount;
      count = count + 1;
    }
  }
`;

const suffixHalf = `
  let big = 0;
  let small = 0;
  for (const item of items) {
    if (item.amount > 100) {
      big = big + 1;
    } else {
      small = small + 1;
    }
  }
  return total + count + big - small;
`;

/** An occurrence tagged with the file it belongs to, for cross-file mergeAdjacentGroups tests. */
const inFile = (file: string, occurrence: CountedOccurrence): CountedOccurrence & { file: string } => ({
  ...occurrence,
  file,
});

/** A cross-file copy nested inside a larger group's region. */
const nested = (start: number, end: number): CountedOccurrence => ({
  ...occurrence(start, end),
  spanCountedElsewhere: true,
  nestedInLargerGroup: true,
});

/** A single-segment occurrence spanning [start, end) for direct mergeAdjacentGroups tests. */
const occurrence = (start: number, end: number): CountedOccurrence => ({
  segments: [{ startTokenIndex: start, endTokenIndex: end }],
  tokenCount: end - start,
  startTokenIndex: start,
  endTokenIndex: end,
  startIndex: start,
  endIndex: end,
  startLine: start,
  endLine: end,
});

describe('duplication: partial gapped-clone merging', () => {
  // The prefix run appears three times (twice followed by a gap and the suffix, once standalone),
  // the suffix run twice: the fragment group cardinalities differ, so only a partial merge can
  // consolidate the two full copies.
  const fullCopy = (name: string, midStatement: string): string =>
    `function ${name}(items) {${prefixHalf}  ${midStatement}\n${suffixHalf}}\n`;
  const prefixOnly = `function shortTail(items) {${prefixHalf}  return total * count;\n}\n`;
  const code =
    fullCopy('alpha', 'console.log("midpoint", total);') +
    fullCopy('beta', 'console.warn("midpoint", total);') +
    prefixOnly;

  it('merges the paired occurrences and retains the exact group with leftovers', () => {
    const metrics = measureCode(code, { language: 'javascript', duplication: { minSimilarityPercent: 100 } });

    // One merged gapped group (the two full copies) plus the retained prefix group with ALL
    // three occurrences; the fully-paired suffix group is subsumed.
    expect(metrics.duplication.duplicateBlockGroupCount).toBe(2);
    const groupSizes = metrics.duplication.duplicateBlockGroups
      .map((group) => group.length)
      .toSorted((left, right) => left - right);
    expect(groupSizes).toEqual([2, 3]);
    // Merged: 2 occurrences x 2 fragments - 2. The retained prefix group's two paired occurrences
    // are already counted inside the merged group, so it adds only its standalone leftover (1);
    // the total matches the unmerged count — no token span is counted twice.
    expect(metrics.duplication.duplicateBlockCount).toBe(3);
    const mergedGroup = metrics.duplication.duplicateBlockGroups.find((group) => group.length === 2) ?? [];
    // Each merged occurrence spans a whole function body, gap included.
    expect((mergedGroup[0]?.endLine ?? 0) - (mergedGroup[0]?.startLine ?? 0)).toBeGreaterThan(15);
  });

  it('does not double-count spans where a retained group overlaps the merged group', () => {
    // alpha repeats the prefix run AFTER its suffix, so the prefix group (x3: alpha start, beta,
    // alpha tail) survives a partial merge alongside the merged gapped group (alpha, beta), and
    // the two OVERLAP. delta is a near-miss copy of alpha and beta as wholes, so the anchored
    // rebuild coalesces each function with the merged group's fragments in it into ONE fragment
    // per copy. The prefix group repeats within alpha, so it stays a group of its own.
    const longSuffix = `${suffixHalf.replace('  return total + count + big - small;\n', '')}  let more = 0;
  for (const item of items) {
    if (item.flagged) {
      more = more + item.amount;
    }
  }
  return total + count + big - small + more;
`;
    const alpha = `function alpha(items) {${prefixHalf}  console.log("midpoint", total);\n${longSuffix}${prefixHalf}}\n`;
    const beta = `function beta(items) {${prefixHalf}  console.warn("midpoint", total);\n${longSuffix}}\n`;
    const delta = beta
      .replace('function beta', 'function delta')
      .replaceAll('total = total + item.amount', 'total = total - item.amount')
      .replaceAll('small = small + 1', 'small = small - 1');
    for (const code of [alpha + beta + delta, delta + beta + alpha, beta + alpha + delta]) {
      const metrics = measureCode(code, { language: 'javascript' });

      // The three functions, and the three exact copies of the prefix.
      expect(metrics.duplication.duplicateBlockGroups.map((group) => group.length)).toEqual([3, 3]);
      // Two redundant functions and alpha's second copy of the prefix.
      expect(metrics.duplication.duplicateBlockCount).toBe(3);
      // The largest occurrence is alpha's whole block, each of its tokens counted once.
      expect(metrics.duplication.maxDuplicateBlockSize).toBe(182);
    }
  });

  // Cross-file nested copies (inside a larger group's region) are not copies of a merged span: they
  // neither pair nor keep their group's standalone copies from merging with an adjacent group. The
  // group holding them stays, because only it reports which files share the fragment it matched.
  it('merges standalone copies while keeping the group that reports nested copies', () => {
    const groupA = [nested(1000, 1010), nested(2000, 2010), occurrence(0, 10), occurrence(50, 60)];
    const groupB = [occurrence(12, 22), occurrence(62, 72), occurrence(112, 122)];

    const merged = mergeAdjacentGroups([groupA, groupB], 20);

    const shapes = merged.map((group) =>
      group.map((entry) => `${entry.startTokenIndex}..${entry.endTokenIndex}/${entry.segments.length}`)
    );
    expect(shapes).toEqual([
      ['0..22/2', '50..72/2'],
      ['12..22/1', '62..72/1', '112..122/1'],
      ['1000..1010/1', '2000..2010/1', '0..10/1', '50..60/1'],
    ]);
    // Every span the merged group covers is counted there alone: the retained groups add only
    // their own unpaired copies.
    expect(merged.map((group) => countRedundantFragments(group))).toEqual([2, 1, 0]);
  });

  // A group whose standalone copies all sit in one file survives selection through a nested copy in
  // another file. Merging pairs only same-file occurrences, so the merged group would cover that one
  // file alone and must not form: its spans stay counted by the groups that remain.
  it('does not form a merged group that covers a single file', () => {
    const groupA = [inFile('a', occurrence(0, 10)), inFile('a', occurrence(50, 60)), inFile('b', nested(1000, 1010))];
    const groupB = [
      inFile('a', occurrence(12, 22)),
      inFile('a', occurrence(62, 72)),
      inFile('d', occurrence(112, 122)),
    ];

    const merged = mergeAdjacentGroups(
      [groupA, groupB],
      20,
      (group) => new Set(group.map(({ file }) => file)).size >= 2
    );

    expect(merged).toEqual([groupA, groupB]);
    // No standalone span was marked as counted elsewhere, so none is left counted by no group.
    expect(
      merged
        .flat()
        .filter(({ nestedInLargerGroup }) => !nestedInLargerGroup)
        .some(({ spanCountedElsewhere }) => spanCountedElsewhere === true)
    ).toBe(false);
  });

  // Three adjacent fragment groups where the first also occurs standalone: after A partially
  // merges with B, the retained A occurrences must not pair AGAIN with C (which would build a
  // competing A+C group); instead the merged A+B group extends with C to the A+B+C fixed point.
  it('extends the merged group across a third adjacent group instead of re-pairing retained occurrences', () => {
    const groupA = [occurrence(0, 10), occurrence(50, 60), occurrence(100, 110)];
    const groupB = [occurrence(12, 22), occurrence(62, 72)];
    const groupC = [occurrence(24, 34), occurrence(74, 84)];

    const merged = mergeAdjacentGroups([groupA, groupB, groupC], 20);

    expect(merged).toHaveLength(2);
    const shapes = merged.map((group) =>
      group.map((entry) => `${entry.startTokenIndex}..${entry.endTokenIndex}/${entry.segments.length}`)
    );
    // Retained A keeps all three occurrences; the single merged group holds both full A+B+C runs.
    expect(shapes).toEqual([
      ['0..10/1', '50..60/1', '100..110/1'],
      ['0..34/3', '50..84/3'],
    ]);
    // A's two paired occurrences are marked as shared with the merged group (no double counting).
    expect(merged[0]?.map((entry) => entry.spanCountedElsewhere === true)).toEqual([true, true, false]);
  });

  it('loses no duplicated-line coverage compared to unmerged reporting', () => {
    const merged = measureCode(code, { language: 'javascript' });
    const split = measureCode(code, { language: 'javascript', duplication: { maxGapTokens: 0 } });

    expect(split.duplication.duplicateBlockGroupCount).toBe(2);
    expect(merged.duplication.duplicateLineCount).toBe(split.duplication.duplicateLineCount);
  });
});

const table = (name: string, offset: number): string => `
function ${name}() {
  return {
    alpha: ${offset + 1}, bravo: ${offset + 2}, charlie: ${offset + 3}, delta: ${offset + 4}, echo: ${offset + 5},
    foxtrot: ${offset + 6}, golf: ${offset + 7}, hotel: ${offset + 8}, india: ${offset + 9}, juliet: ${offset + 10},
    kilo: ${offset + 11}, lima: ${offset + 12}, mike: ${offset + 13}, november: ${offset + 14}, oscar: ${offset + 15},
  };
}
`;

const stringTable = (name: string, quote: string): string => `
function ${name}() {
  return {
    alpha: ${quote}one${quote}, bravo: ${quote}two${quote}, charlie: ${quote}three${quote}, delta: ${quote}four${quote}, echo: ${quote}five${quote},
    foxtrot: ${quote}six${quote}, golf: ${quote}seven${quote}, hotel: ${quote}eight${quote}, india: ${quote}nine${quote}, juliet: ${quote}ten${quote},
    kilo: ${quote}eleven${quote}, lima: ${quote}twelve${quote}, mike: ${quote}thirteen${quote}, november: ${quote}fourteen${quote}, oscar: ${quote}fifteen${quote},
  };
}
`;

describe('duplication: literal-density guard', () => {
  it('rejects same-shape tables with different values but keeps true table copies', () => {
    const differentValues = measureCode(table('alpha', 0) + table('beta', 20), { language: 'javascript' });
    const identicalValues = measureCode(table('alpha', 0) + table('beta', 0), { language: 'javascript' });

    expect(differentValues.duplication.duplicateBlockGroupCount).toBe(0);
    expect(identicalValues.duplication.duplicateBlockGroupCount).toBe(1);
  });

  it('matches copied tables across quote styles but not across number values', () => {
    // Formatters rewrite quote style on paste, so delimiters are not literal-value differences.
    const mixedQuotes = measureCode(stringTable('alpha', "'") + stringTable('beta', '"'), { language: 'javascript' });
    const differentWords = measureCode(
      stringTable('alpha', "'") + stringTable('beta', "'").replaceAll('one', 'uno').replaceAll('two', 'dos'),
      { language: 'javascript' }
    );

    expect(mixedQuotes.duplication.duplicateBlockGroupCount).toBe(1);
    expect(differentWords.duplication.duplicateBlockGroupCount).toBe(0);
  });

  it('still detects a statement-run clone containing one dense statement with different values', () => {
    // The run itself is logic-heavy (below the density bound), so the small embedded array's
    // values must not break the match: density is a property of the candidate region, and the
    // coarse per-statement prefilter must not fold values the region-level rule would ignore.
    const metrics = measureCode(statementRun('One', '1, 2, 3, 4') + statementRun('Two', '5, 6, 7, 8'), {
      language: 'javascript',
    });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(1);
  });
});

const statementRun = (suffix: string, arrayValues: string): string => `
const first${suffix} = compute(alpha${suffix}, beta${suffix});
const weights${suffix} = [${arrayValues}];
const second${suffix} = combine(first${suffix}, weights${suffix});
if (second${suffix} > first${suffix}) {
  report(second${suffix} - first${suffix});
} else {
  report(first${suffix} - second${suffix});
}
`;

const scatteredEditClone = (name: string, item: string, weightMember: string, operator: string): string => `
function ${name}(entries, factor) {
  let accumulated = 0;
  for (const ${item} of entries) {
    const scaled = ${item}.${weightMember} * ${item}.quantity;
    if (${item}.special) {
      accumulated ${operator} scaled * 0.5;
    } else {
      accumulated += scaled;
    }
  }
  console.log('accumulated', accumulated, factor);
  return accumulated * (1 + factor);
}
`;

const pythonMethodClone = (name: string, weight: string, operator: string): string => `
    def ${name}(self, entries, factor):
        accumulated = 0
        for item in entries:
            scaled = item.${weight} * item.quantity
            if item.special:
                accumulated ${operator} scaled * 0.5
            else:
                accumulated += scaled
        print('accumulated', accumulated, factor)
        return accumulated * (1 + factor)
`;

const callRunClone = (name: string, first: string, second: string, argA: string, argB: string): string => `
function ${name}(${argA}, ${argB}) {
  ${first}(${argA}, ${argB});
  ${second}(${argA}, ${argB});
  validate${name}(${argA}, ${argB});
  finish${name}(${argA}, ${argB});
  log${name}(${argA}, ${argB});
  emit${name}(${argA}, ${argB});
}
`;

const dispatchPredicate = (name: string, values: string[]): string => `
function ${name}(node) {
  return (
    ${values.map((value) => `node.kind === '${value}'`).join(' ||\n    ')}
  );
}
`;

const selfCloneRun = (suffix: string, argument: string): string => `
  const first${suffix} = compute(alpha${suffix}, beta${suffix});
  const second${suffix} = combine(first${suffix}, ${argument});
  if (second${suffix} > first${suffix}) {
    report(second${suffix} - first${suffix});
  } else {
    report(first${suffix} + second${suffix});
  }
  log('done', first${suffix}, second${suffix});
`;

const fragmentedCopy = (name: string, middle: string, plusOp: string, minusOp: string): string => `
function ${name}(items) {
  let total = 0;
  let count = 0;
  for (const item of items) {
    if (item.status === 'paid') {
      total = total ${plusOp} item.amount;
      count = count + 1;
    }
  }
  ${middle}
  let big = 0;
  let small = 0;
  for (const item of items) {
    if (item.amount > 100) {
      big = big + 1;
    } else {
      small = small ${minusOp} 1;
    }
  }
  return total + count + big - small;
}
`;

const fragmentedMiddle = (name: string, level: string, bonus: string): string =>
  `const ${name} = items.filter((item) => item.${level} > 3).map((item) => item.${bonus}).reduce((a, b) => a + b, 0);`;

describe('duplication: near-miss (Type-3) clones', () => {
  // The two copies differ in a member name, an operator, and scattered renames, so no exact
  // fragment reaches minTokens and gap merging never fires: only the similarity pipeline
  // (n-gram filtration + token-LCS verification) can pair them.
  const nearMissPair =
    scatteredEditClone('totalPrice', 'item', 'price', '+=') + scatteredEditClone('totalWeight', 'row', 'weight', '-=');

  it('detects a clone with scattered small edits that the exact pipeline misses', () => {
    const metrics = measureCode(nearMissPair, { language: 'javascript' });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(1);
    expect(metrics.duplication.duplicateBlockCount).toBe(1);
    const group = metrics.duplication.duplicateBlockGroups[0] ?? [];
    expect(group.length).toBe(2);
    // Each occurrence spans its whole function body, edited tokens included.
    expect((group[0]?.endLine ?? 0) - (group[0]?.startLine ?? 0)).toBeGreaterThan(10);
    expect(metrics.duplication.duplicationRatio).toBeLessThanOrEqual(1);
  });

  it('reports exact matches only when minSimilarityPercent is 100', () => {
    const metrics = measureCode(nearMissPair, {
      language: 'javascript',
      duplication: { minSimilarityPercent: 100 },
    });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(0);
  });

  it('clusters three similar copies into one group', () => {
    const tripled = nearMissPair + scatteredEditClone('totalVolume', 'box', 'volume', '+=');
    const metrics = measureCode(tripled, { language: 'javascript' });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(1);
    expect(metrics.duplication.duplicateBlockGroups[0]?.length).toBe(3);
    expect(metrics.duplication.duplicateBlockCount).toBe(2);
  });

  it('does not pair structurally different functions', () => {
    const different = `
function firstShape(entries) {
  const seen = new Map();
  for (const entry of entries) {
    seen.set(entry.key, (seen.get(entry.key) ?? 0) + entry.count);
  }
  return [...seen.values()].filter((value) => value > 10).map((value) => value * 2);
}
function secondShape(limit, step) {
  let cursor = 0;
  const results = [];
  while (cursor < limit) {
    try {
      results.push(fetchChunk(cursor, step));
    } catch (error) {
      console.error('chunk failed', cursor, error);
      break;
    }
    cursor += step;
  }
  return results;
}
`;
    const metrics = measureCode(different, { language: 'javascript' });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(0);
  });

  describe('the lines a copy counts do not depend on the order of the copies', () => {
    it('counts the lines its copies share between them, wherever they stand', () => {
      // f1 shares all but two of its statements with f2 and those two with f0, so every line of it
      // is duplicated, which no single copy shows.
      const copies = rewrittenCopies([[2, 6, 10, 14, 18, 22], [10, 14, 18, 22], [18, 22], [22]]);
      for (const count of [countWithinFile, countAcrossFiles]) {
        expect(count(copies, 590, [0, 1, 2, 3])).toEqual([27, 29, 29, 28]);
        expect(count(copies, 590, [3, 2, 1, 0])).toEqual([27, 29, 29, 28]);
      }
    });

    it('counts the same lines of copies matched with their statements in a canonical order', () => {
      const copies = [[], [0, 6, 12]].map(
        (rewritten: number[], index) =>
          `export function copy${index}(items) {\n  let sum = 0;\n${Array.from({ length: 14 }, (_, position) =>
            rewritten.includes(position) ? `  alt${position} = ${position};\n` : wideStatement(position)
          ).join('')}  return sum;\n}\n`
      );
      for (const count of [countWithinFile, countAcrossFiles]) {
        expect(count(copies, 700, [1, 0])).toEqual(count(copies, 700, [0, 1]));
      }
    });

    it('counts the same lines of two copies of equal length, whichever comes first', () => {
      // Each rewrites six statements, so their longest common subsequence is not unique and the
      // one marked depends on the side the alignment starts from.
      const copies = rewrittenCopies([
        [3, 4, 8, 13, 14, 19],
        [5, 8, 11, 12, 17, 23],
      ]);
      for (const count of [countWithinFile, countAcrossFiles]) {
        expect(count(copies, 590, [1, 0])).toEqual(count(copies, 590, [0, 1]));
      }
      // Both detectors start the alignment from the same side.
      expect(countAcrossFiles(copies, 590, [0, 1])).toEqual(countWithinFile(copies, 590, [0, 1]));
    });

    it('counts the same lines of two copies matched on a core, whichever comes first', () => {
      // One statement of two halves, exchanged in the second copy, between statements the copies
      // do not share: only a half matches, and which one follows the side the match starts from.
      const copies = [0, 1].map((index) => {
        const halves = ['alpha', 'beta'].map((name) =>
          Array.from(
            { length: 10 },
            (_, term) =>
              `${name}${term}(incoming) * ${name}${term}Two(incoming)${term % 4 === 3 ? ` + ${term + index * 100}` : ''}`
          )
        );
        const [first = [], second = []] = index === 0 ? halves : halves.toReversed();
        return `function f${index}(incoming) {\n${unsharedStatements(`pre${index}`, index)}  const mix = ${first.join(' + ')} +\n    ${second.join(' +\n    ')};\n${unsharedStatements(`post${index}`, index + 1)}  return mix;\n}\n`;
      });
      for (const count of [countWithinFile, countAcrossFiles]) {
        expect(count(copies, 50, [1, 0])).toEqual(count(copies, 50, [0, 1]));
      }
    });

    it('counts the same lines with two equally similar copies in either order', () => {
      // f1 is as similar to f0 as to f2, and lays out a statement f0 rewrites over three lines, so
      // the lines either of them matches alone differ by two.
      const copies = rewrittenCopies([[2, 6], [6], [6, 10]]);
      copies[1] = (copies[1] ?? '').replace(
        'state.value = Math.min(state.value * 3, state.limit) + Math.abs(state.offset);',
        'state.value =\n    Math.min(state.value * 3, state.limit) +\n    Math.abs(state.offset);'
      );
      for (const count of [countWithinFile, countAcrossFiles]) {
        expect(count(copies, 650, [2, 1, 0])).toEqual(count(copies, 650, [0, 1, 2]));
      }
    });
  });

  it('appends an edited third copy to the exact group of its two identical siblings', () => {
    // Copy-paste-then-edit: two identical copies form an exact group; the edited copy must still
    // be found by anchoring on a reported block instead of being suppressed by it.
    const threeCopies =
      scatteredEditClone('alpha', 'item', 'price', '+=') +
      scatteredEditClone('beta', 'item', 'price', '+=') +
      scatteredEditClone('gamma', 'row', 'weight', '-=');
    const metrics = measureCode(threeCopies, { language: 'javascript' });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(1);
    expect(metrics.duplication.duplicateBlockGroups[0]?.length).toBe(3);
    expect(metrics.duplication.duplicateBlockCount).toBe(2);
  });

  it('merges two exact pairs bridged by a fifth similar copy into one group', () => {
    // The bridge copy is similar to both exact pairs, so the whole verified component must
    // become ONE group instead of extending only the first pair.
    const bridged =
      scatteredEditClone('p1', 'item', 'price', '+=') +
      scatteredEditClone('p2', 'item', 'price', '+=') +
      scatteredEditClone('w1', 'row', 'weight', '-=') +
      scatteredEditClone('w2', 'row', 'weight', '-=') +
      scatteredEditClone('v1', 'box', 'volume', '+=');
    const metrics = measureCode(bridged, { language: 'javascript' });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(1);
    expect(metrics.duplication.duplicateBlockGroups[0]?.length).toBe(5);
    expect(metrics.duplication.duplicateBlockCount).toBe(4);
  });

  it('coalesces exact fragments per copy and counts mixed groups order-independently', () => {
    // A and B share an exact prefix AND an exact suffix, split by over-large differing middles
    // (two exact groups, multi-fragment copies); C carries scattered operator edits so only the
    // near-miss phase finds it. The component must become ONE group with ONE occurrence per copy
    // (A and B as the whole functions C resembles, their prefix and suffix fragments coalesced
    // into them), and the count must be 2 in every source order: without the coalescing and
    // sum-minus-max counting, the same family reported five occurrences and a
    // source-order-dependent count.
    const exactA = fragmentedCopy('alpha', fragmentedMiddle('bonusA', 'level', 'bonus'), '+', '+');
    const exactB = fragmentedCopy('beta', fragmentedMiddle('bonusB', 'rank', 'extra'), '+', '+');
    const edited = fragmentedCopy('gamma', fragmentedMiddle('bonusC', 'depth', 'weight'), '-', '-');

    for (const code of [exactA + exactB + edited, edited + exactA + exactB]) {
      const metrics = measureCode(code, { language: 'javascript' });
      expect(metrics.duplication.duplicateBlockGroupCount).toBe(1);
      expect(metrics.duplication.duplicateBlockGroups[0]?.length).toBe(3);
      expect(metrics.duplication.duplicateBlockCount).toBe(2);
    }
  });

  it('keeps a block-internal self-clone as a group of its own when a near-miss sibling joins', () => {
    // A run repeated inside one function and that function's similar sibling are two things to
    // extract: the sibling must neither join the run's copies nor collapse them into one span.
    const selfClone = `function alpha(input) {${selfCloneRun('A', 'input')}${selfCloneRun('B', 'input')}}\n`;
    const sibling = `function beta(value) {${selfCloneRun('C', 'value')}${selfCloneRun('D', 'value')}}\n`
      .replaceAll('report(secondC - firstC)', 'report(secondC * firstC)')
      .replaceAll('report(firstD + secondD)', 'report(firstD * secondD)')
      .replaceAll("log('done'", "log('finished'");
    const alone = measureCode(selfClone, { language: 'javascript' });
    const withSibling = measureCode(selfClone + sibling, { language: 'javascript' });

    const spans = [alone, withSibling].map(({ duplication }) =>
      duplication.duplicateBlockGroups.map((group) => group.map((copy) => `${copy.startLine}-${copy.endLine}`))
    );
    expect(spans).toEqual([
      [['2-9', '11-18']],
      [
        ['1-19', '20-38'],
        ['2-9', '11-18'],
      ],
    ]);
    expect(withSibling.duplication.duplicateBlockCount).toBe(2);
  });

  it('leaves an exact clone running into the next function out of the group of one function', () => {
    // alpha with its neighbor repeats exactly; gamma is an edited copy of alpha alone. The exact
    // clone covers code gamma never matched, so it stays a group of its own.
    const code = [
      leadFunction('alpha', 2),
      neighborFunction('alphaNext'),
      leadFunction('beta', 2),
      neighborFunction('betaNext'),
      leadFunction('gamma', 3),
    ].join('\n');
    const { duplicateBlockGroups } = measureCode(code, {
      language: 'javascript',
      duplication: { minTokens: 30 },
    }).duplication;

    expect(duplicateBlockGroups.map((group) => group.map((copy) => `${copy.startLine}-${copy.endLine}`))).toEqual([
      ['1-19', '21-39'],
      ['1-8', '21-28', '41-48'],
    ]);
  });

  it('counts the same lines of an edited copy joined to its original by a gapped clone, within a file and across files', () => {
    // The statements between the exact runs differ in one operator; the gaps of the gapped clone
    // are not reported content in either placement.
    const duplication = { minTokens: 20, minSimilarityPercent: 80 };
    const original = gapRepeatedFunction('alpha', '+');
    const edited = gapRepeatedFunction('gamma', '-');
    const within = measureCode(original + edited, { language: 'javascript', duplication }).duplication;
    const across = measureJavaScriptFiles({ 'a.js': original, 'b.js': edited }, duplication);

    const originalLineCount = original.split('\n').length - 1;
    expect(within.duplicateLineNumbers.filter((line) => line > originalLineCount).length).toBe(
      across.duplicateLineNumbersByFile['b.js']?.length
    );
    expect(across.duplicateLineNumbersByFile['b.js']?.length).toBe(originalLineCount);
  });

  it('keeps the line an exact run ends on when the functions around it are listed as whole copies', () => {
    // The shared `report(total);` is followed on its line by statements the functions do not
    // share, so most tokens of the line are unmatched in the whole function, yet the exact run
    // reaches it.
    const accumulation = Array.from(
      { length: 25 },
      (_, index) => `  total += items.field${index} * items.value${index};`
    ).join('\n');
    const first = `function alpha(items) {\n  let total = 0;\n${accumulation}\n  report(total); throw new Error("oops");\n}\n`;
    const second = `function beta(items) {\n  let total = 0;\n${accumulation}\n  report(total); while (items.length) { items.pop(); }\n}\n`;
    const duplication = { minTokens: 20 };

    const across = measureJavaScriptFiles({ 'a.js': first, 'b.js': second }, duplication);
    expect(across.duplicateLineNumbersByFile['b.js']).toContain(28);
    const within = measureCode(first + second, { language: 'javascript', duplication }).duplication;
    expect(within.duplicateLineNumbers).toEqual(expect.arrayContaining([28, 57]));
  });

  it('counts what an edited copy shares with identical copies when it also holds another clone', () => {
    // alpha and beta are identical; gamma replaces their middle statement with a run pasted from
    // `other`. gamma thus overlaps a reported clone (the run) just as alpha and beta do (each
    // other), and must still be listed with them and count the lines it shares with them: as many
    // lines as when the four functions stand in four files, in every source order.
    const functions = [
      familyClone('alpha', 'console.log("midpoint", total);'),
      familyClone('beta', 'console.log("midpoint", total);'),
      familyClone('gamma', selfCloneRun('A', 'items').trim()),
      `function other(input) {${selfCloneRun('B', 'input')}}\n`,
    ];
    const gamma = functions[2] ?? '';
    const sources = Object.fromEntries(functions.map((code, index) => [`${index}.js`, code]));
    // What the exact pipeline reports of gamma differs with the limit and with the placement.
    for (const minTokens of [40, 60, 100]) {
      const acrossLineCount = measureJavaScriptFiles(sources, { minTokens }).duplicateLineNumbersByFile['2.js']?.length;
      expect(acrossLineCount).toBeGreaterThan(20);
      const code = functions.join('');
      const firstLine = code.slice(0, code.indexOf(gamma)).split('\n').length;
      const lastLine = firstLine + gamma.trimEnd().split('\n').length - 1;
      const { duplicateLineNumbers } = measureCode(code, {
        language: 'javascript',
        duplication: { minTokens },
      }).duplication;
      expect(duplicateLineNumbers.filter((line) => firstLine <= line && line <= lastLine).length).toBe(acrossLineCount);
    }
    const across = measureJavaScriptFiles(sources);
    expect(across.groups.map((group) => group.files)).toEqual([
      ['0.js', '1.js', '2.js'],
      ['2.js', '3.js'],
    ]);
    const acrossLineCount = across.duplicateLineNumbersByFile['2.js']?.length;

    for (const order of [
      [0, 1, 2, 3],
      [2, 3, 0, 1],
      [3, 0, 2, 1],
    ]) {
      const code = order.map((index) => functions[index]).join('');
      const firstLine = code.slice(0, code.indexOf(gamma)).split('\n').length;
      const lastLine = firstLine + gamma.trimEnd().split('\n').length - 1;
      const { duplication } = measureCode(code, { language: 'javascript' });

      expect(
        duplication.duplicateBlockGroups.map((group) => group.length).toSorted((left, right) => left - right)
      ).toEqual([2, 3]);
      expect(duplication.duplicateLineNumbers.filter((line) => firstLine <= line && line <= lastLine).length).toBe(
        acrossLineCount
      );
    }
  });

  it('detects clones nested inside a single enclosing wrapper', () => {
    // A describe()/IIFE wrapper is itself an eligible block spanning the whole file; candidate
    // selection must descend through it instead of comparing the lone wrapper to nothing.
    const wrapped = `describe('suite', () => {${nearMissPair}});`;
    const iife = `(function () {${nearMissPair}})();`;

    expect(measureCode(wrapped, { language: 'javascript' }).duplication.duplicateBlockGroupCount).toBe(1);
    expect(measureCode(iife, { language: 'javascript' }).duplication.duplicateBlockGroupCount).toBe(1);
  });

  it('detects clones inside a single Python class body', () => {
    const singleClass = `class Totals:${pythonMethodClone('total_price', 'price', '+=')}${pythonMethodClone('total_weight', 'weight', '-=')}`;

    expect(measureCode(singleClass, { language: 'python' }).duplication.duplicateBlockGroupCount).toBe(1);
  });

  it('does not pair same-skeleton functions calling entirely different APIs', () => {
    // Punctuation and keywords dominate a token-level LCS, so without the content gate these two
    // unrelated call runs would exceed 70% structural similarity.
    const code =
      callRunClone('One', 'parse', 'persist', 'record', 'ctx') +
      callRunClone('Two', 'connect', 'upload', 'asset', 'session');

    expect(measureCode(code, { language: 'javascript' }).duplication.duplicateBlockGroupCount).toBe(0);
  });

  it('does not pair dispatch predicates differing in every literal value', () => {
    // `x.kind === '...' || ...` chains sit below the literal-density bound yet reduce to a
    // content-free skeleton; folding literal values plus the content gate must reject them. The
    // branch counts differ so the exact pipeline (which abstracts literals by design) cannot
    // match either: this pins the near-miss phase's rejection specifically.
    const code =
      dispatchPredicate('isLoop', ['for', 'while', 'do', 'for_in', 'for_of', 'loop', 'repeat', 'until']) +
      dispatchPredicate('isJump', ['break', 'continue', 'return', 'throw', 'goto', 'yield', 'await', 'halt', 'exit']);
    const metrics = measureCode(code, { language: 'javascript' });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(0);
  });

  it('honors a stricter similarity threshold', () => {
    // Consistent renames are anonymized away, so only the member name and the operator differ:
    // the pair sits just below 99% similarity.
    const strict = measureCode(nearMissPair, { language: 'javascript', duplication: { minSimilarityPercent: 99 } });
    const lenient = measureCode(nearMissPair, { language: 'javascript', duplication: { minSimilarityPercent: 70 } });

    expect(strict.duplication.duplicateBlockGroupCount).toBe(0);
    expect(lenient.duplication.duplicateBlockGroupCount).toBe(1);
  });
});

describe('duplication: fingerprint integrity', () => {
  it('does not equate regions whose only difference is a djb2-colliding token', () => {
    // hashText('p1v') === hashText('p70'): with a single shared per-token hash the whole-body
    // fingerprints would collide and the two functions would match exactly (one group even with
    // gap merging disabled). The correct result under maxGapTokens: 0 is the two exact halves
    // around the differing member access, i.e. two groups.
    const metrics = measureCode(memberClone('alpha', 'p1v') + memberClone('beta', 'p70'), {
      language: 'javascript',
      duplication: { maxGapTokens: 0, minSimilarityPercent: 100 },
    });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(2);
  });
});

describe('duplication: detection options', () => {
  it('honors a raised minTokens', () => {
    const metrics = measureCode(jsClonePair, { language: 'javascript', duplication: { minTokens: 500 } });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(0);
  });

  it('honors a lowered minTokens', () => {
    const shortPair = 'function a(x) { return x + 1; }\nfunction b(y) { return y + 1; }\n';
    const defaults = measureCode(shortPair, { language: 'javascript' });
    const lowered = measureCode(shortPair, { language: 'javascript', duplication: { minTokens: 5 } });

    expect(defaults.duplication.duplicateBlockGroupCount).toBe(0);
    expect(lowered.duplication.duplicateBlockGroupCount).toBeGreaterThanOrEqual(1);
  });
});

const leadFunction = (name: string, addend: number): string =>
  `function ${name}(a, b) {\n  const x = a + 1;\n  const y = b + ${addend};\n  const z = x * y;\n  const w = z + 1;\n  const v = w + 2;\n  return v > 10 ? v : 10;\n}\n`;
const neighborFunction = (name: string): string =>
  `function ${name}(items) {\n  let count = 0;\n  while (items.length > 0) {\n    const item = items.pop();\n    if (item.active) {\n      count += 1;\n    }\n  }\n  return count;\n}\n`;
const gapRepeatedFunction = (name: string, operator: string): string =>
  `function ${name}(items, offset) {\n  let total = 0;\n  let count = 0;\n${[1, 2, 3, 4]
    .map(
      (step) =>
        `  let first${step} = items.length * ${step} + offset;\n  notify(first${step}, items[${step}].name, total, count);\n  const v${step} = total ${operator} count * ${step};\n`
    )
    .join('')}  return total + count;\n}\n`;

/** Statements two functions do not share, enough of them that the functions are no copies as wholes. */
const surroundingsA = `  initialize(items);
  const lookup = new Map(items.map((item) => [item.id, item]));
  audit.record(lookup.size, Date.now());`;
const surroundingsB = `  const prepared = prepare(rows);
  if (!prepared.ready) {
    throw new Error('not ready');
  }
  for (const key of Object.keys(prepared.options)) {
    logger.debug(key);
  }`;

const embeddedRun = (a: string, b: string): string => `
  const first = compute(${a}, seed);
  const second = combine(first, ${b});
  if (second > first) {
    report(second - first);
  } else {
    report(first + second);
  }
  log('done', first, second);
`;

describe('duplication: cross-file clones', () => {
  const fileA = logicClone('alpha', 'console.log("midpoint", total);');
  const fileB = logicClone('renamed', 'console.log("midpoint", total);')
    .replaceAll('item', 'entry')
    .replaceAll('total', 'sum');
  const unrelated = 'export const unrelated = (x) => x * 2;\n';

  it('detects a consistently renamed clone across files', () => {
    const metrics = measureCrossFileDuplication([
      { file: 'a.js', ...collectCrossFileDuplicationFileData(fileA, { language: 'javascript' }) },
      { file: 'b.js', ...collectCrossFileDuplicationFileData(fileB, { language: 'javascript' }) },
      { file: 'c.js', ...collectCrossFileDuplicationFileData(unrelated, { language: 'javascript' }) },
    ]);

    expect(metrics.groups.length).toBe(1);
    expect(metrics.duplicateBlockCount).toBe(1);
    expect(metrics.groups[0]?.files).toEqual(['a.js', 'b.js']);
    expect(metrics.duplicateBlockGroupCountByFile).toEqual({ 'a.js': 1, 'b.js': 1 });
  });

  it('reports exact matched code lines per file and omits candidates-only files', () => {
    const metrics = measureCrossFileDuplication([
      { file: 'a.js', ...collectCrossFileDuplicationFileData(fileA, { language: 'javascript' }) },
      { file: 'b.js', candidates: collectCrossFileDuplicationFileData(fileB, { language: 'javascript' }).candidates },
    ]);

    expect(metrics.groups.length).toBe(1);
    const occurrence = metrics.groups[0]?.occurrences.find(({ file }) => file === 'a.js');
    const aLines = metrics.duplicateLineNumbersByFile['a.js'] ?? [];
    // a.js supplied its token stream, so its entry lists exactly the matched code lines: sorted,
    // within the occurrence's bounds, and no larger than the file's code lines.
    expect(aLines.length).toBeGreaterThan(0);
    expect(aLines).toEqual([...aLines].toSorted((left, right) => left - right));
    expect(aLines[0]).toBeGreaterThanOrEqual(occurrence?.startLine ?? 0);
    expect(aLines.at(-1)).toBeLessThanOrEqual(occurrence?.endLine ?? 0);
    // b.js supplied only candidates: its matched lines are unknowable, so it has no entry rather
    // than an approximate bounding range.
    expect(Object.hasOwn(metrics.duplicateLineNumbersByFile, 'b.js')).toBe(false);
  });

  it('does not match code calling different APIs exactly', () => {
    // Renaming the invoked member (.amount -> .price) is a semantic change, not a rename; with
    // near-miss matching on, the copy is a Type-3 clone instead, exactly as within one file.
    const differentApi = fileB.replaceAll('.amount', '.price');
    const options = { language: 'javascript', duplication: { minSimilarityPercent: 100 } };
    const metrics = measureCrossFileDuplication(
      [
        { file: 'a.js', ...collectCrossFileDuplicationFileData(fileA, options) },
        { file: 'b.js', ...collectCrossFileDuplicationFileData(differentApi, options) },
      ],
      options.duplication
    );

    expect(metrics.groups).toEqual([]);
  });

  it('ignores repeats confined to a single file', () => {
    const doubled = fileA + logicClone('beta', 'console.log("midpoint", total);');
    const metrics = measureCrossFileDuplication([
      { file: 'a.js', ...collectCrossFileDuplicationFileData(doubled, { language: 'javascript' }) },
      { file: 'b.js', ...collectCrossFileDuplicationFileData(unrelated, { language: 'javascript' }) },
    ]);

    expect(metrics.groups).toEqual([]);
  });

  it('honors the minTokens option', () => {
    // The option applies to collection (catalogued candidates) and to the project-level window
    // matching, so it must be passed to both.
    const metrics = measureCrossFileDuplication(
      [
        {
          file: 'a.js',
          ...collectCrossFileDuplicationFileData(fileA, { language: 'javascript', duplication: { minTokens: 500 } }),
        },
        {
          file: 'b.js',
          ...collectCrossFileDuplicationFileData(fileB, { language: 'javascript', duplication: { minTokens: 500 } }),
        },
      ],
      { minTokens: 500 }
    );

    expect(metrics.groups).toEqual([]);
  });

  it('counts groups correctly for files named like Object.prototype members', () => {
    const metrics = measureCrossFileDuplication([
      { file: 'constructor', ...collectCrossFileDuplicationFileData(fileA, { language: 'javascript' }) },
      { file: 'toString', ...collectCrossFileDuplicationFileData(fileA, { language: 'javascript' }) },
    ]);

    expect(metrics.duplicateBlockGroupCountByFile).toEqual({ constructor: 1, toString: 1 });
  });

  it('detects a wholly copied single-statement file', () => {
    // A lone top-level statement that is not a catalogued block type (an exported table) must
    // still produce a full-run candidate.
    const singleStatementFile = `export const lookup = {
  alpha: 'one', bravo: 'two', charlie: 'three', delta: 'four', echo: 'five',
  foxtrot: 'six', golf: 'seven', hotel: 'eight', india: 'nine', juliet: 'ten',
  kilo: 'eleven', lima: 'twelve', mike: 'thirteen', november: 'fourteen', oscar: 'fifteen',
};
`;
    const metrics = measureCrossFileDuplication([
      { file: 'a.js', ...collectCrossFileDuplicationFileData(singleStatementFile, { language: 'javascript' }) },
      { file: 'b.js', ...collectCrossFileDuplicationFileData(singleStatementFile, { language: 'javascript' }) },
    ]);

    expect(metrics.groups.length).toBe(1);
    expect(metrics.groups[0]?.files).toEqual(['a.js', 'b.js']);
  });

  it('detects a wholly copied file through the container run candidate', () => {
    // Two top-level statements make the file's statement run the matching candidate.
    const wholeFile = 'const limit = 10;\n' + logicClone('gamma', 'console.log("midpoint", total);');
    const metrics = measureCrossFileDuplication([
      { file: 'a.js', ...collectCrossFileDuplicationFileData(wholeFile, { language: 'javascript' }) },
      { file: 'b.js', ...collectCrossFileDuplicationFileData(wholeFile, { language: 'javascript' }) },
    ]);

    expect(metrics.groups.length).toBe(1);
    expect(metrics.groups[0]?.occurrences).toEqual([
      { file: 'a.js', startLine: 1, endLine: expect.any(Number), lineNumbers: expect.any(Array), tokenCount: 117 },
      { file: 'b.js', startLine: 1, endLine: expect.any(Number), lineNumbers: expect.any(Array), tokenCount: 117 },
    ]);
  });

  it('matches a copy-pasted statement run embedded in different surrounding code', () => {
    // The run is neither a catalogued block nor a full container run in either file, so only the
    // project-level window index can see that it repeats.
    const fileA = `function alpha(items) {\n${surroundingsA}${embeddedRun('items', 'items')}}\n`;
    const fileB = `function beta(rows) {\n${surroundingsB}${embeddedRun('rows', 'prepared')}}\n`;
    const metrics = measureCrossFileDuplication([
      { file: 'a.js', ...collectCrossFileDuplicationFileData(fileA, { language: 'javascript' }) },
      { file: 'b.js', ...collectCrossFileDuplicationFileData(fileB, { language: 'javascript' }) },
    ]);

    expect(metrics.groups.length).toBe(1);
    expect(metrics.groups[0]?.files).toEqual(['a.js', 'b.js']);
    // The matched region is the embedded run, not the whole differing function body.
    expect(metrics.groups[0]?.occurrences.map(({ startLine, endLine }) => [startLine, endLine])).toEqual([
      [5, 12],
      [9, 16],
    ]);
  });

  it('merges cross-file fragments split by one edited statement under maxGapTokens', () => {
    // The two functions differ by one middle statement (log vs warn), so the exact prefix and
    // suffix runs match across files and must merge into ONE gapped cross-file group.
    const gappedA = logicClone('alpha', 'console.log("midpoint", total);');
    const gappedB = logicClone('renamed', 'console.warn("midpoint", sum);')
      .replaceAll('item', 'entry')
      .replaceAll('total', 'sum');
    const sources = [
      { file: 'a.js', ...collectCrossFileDuplicationFileData(gappedA, { language: 'javascript' }) },
      { file: 'b.js', ...collectCrossFileDuplicationFileData(gappedB, { language: 'javascript' }) },
    ];
    // Near-miss detection would list the two functions as whole copies whatever the gap merging does.
    const merged = measureCrossFileDuplication(sources, { minSimilarityPercent: 100 });
    const split = measureCrossFileDuplication(sources, { maxGapTokens: 0, minSimilarityPercent: 100 });

    expect(merged.groups.length).toBe(1);
    expect(merged.groups[0]?.files).toEqual(['a.js', 'b.js']);
    // Each merged occurrence spans the whole function body, gap included.
    const occurrence = merged.groups[0]?.occurrences[0];
    expect((occurrence?.endLine ?? 0) - (occurrence?.startLine ?? 0)).toBeGreaterThan(15);
    // Both matched fragments still count, mirroring within-file gap-merge counting.
    expect(merged.duplicateBlockCount).toBe(2);
    expect(split.groups.length).toBe(2);
  });

  it('handles project-scale window candidate counts', () => {
    // 220 files x 600 shared statement pairs yield ~132k cross-file window candidates, past V8's
    // ~124k call-argument limit: spreading the candidate array (e.g. `push(...)`) crashes with
    // RangeError under Node while Bun/JSC tolerates it, so this guards the accumulation pattern.
    // Tokens are synthesized directly (no parsing) to keep the corpus cheap: each pair is its own
    // two-statement container whose window repeats in every file, so each occurrence is maximal.
    const files = [];
    for (let fileIndex = 0; fileIndex < 220; fileIndex++) {
      const tokens: Token[] = [];
      const containerStatements: TokenRange[][] = [];
      for (let pair = 0; pair < 600; pair++) {
        const statements: TokenRange[] = [];
        for (const part of ['a', 'b']) {
          const start = tokens.length;
          for (let position = 0; position < 3; position++) {
            const text = `s${pair}${part}${position}`;
            let hash = 5381;
            let hash2 = 2_166_136_261;
            for (const character of text) {
              hash = Math.imul(hash, 33) + (character.codePointAt(0) ?? 0);
              hash2 = Math.imul(hash2 ^ (character.codePointAt(0) ?? 0), 16_777_619);
            }
            tokens.push({ kind: 'text', text, textHash: hash, textHash2: hash2, startRow: start, endRow: start });
          }
          statements.push({
            startTokenIndex: start,
            endTokenIndex: tokens.length,
            startIndex: start,
            endIndex: tokens.length,
            startLine: start,
            endLine: tokens.length,
          });
        }
        containerStatements.push(statements);
      }
      files.push({ file: `file${fileIndex}.js`, candidates: [], tokens, containerStatements });
    }

    const metrics = measureCrossFileDuplication(files, { minTokens: 6, maxGapTokens: 0 });

    expect(metrics.groups.length).toBeGreaterThan(0);
  });
});

describe('duplication: invariants over the per-language fixtures', () => {
  for (const { file, language } of fixtureExpectations) {
    it(`derives the ratio from code lines and keeps line numbers inside reported blocks in ${language}`, () => {
      const metrics = measureCode(readDuplicationFixture(file), { language });
      const { duplication, lines } = metrics;

      expect(duplication.duplicationRatio).toBe(duplication.duplicateLineCount / lines.code);
      expect(duplication.duplicateLineNumbers).toHaveLength(duplication.duplicateLineCount);
      expect(duplication.duplicateLineNumbers).toEqual([...duplication.duplicateLineNumbers].toSorted((a, b) => a - b));
      // Every duplicated line lies inside some reported occurrence, and each occurrence covers
      // at least one duplicated line.
      const occurrences = duplication.duplicateBlockGroups.flat();
      for (const line of duplication.duplicateLineNumbers) {
        expect(occurrences.some(({ startLine, endLine }) => startLine <= line && line <= endLine)).toBe(true);
      }
      for (const { startLine, endLine } of occurrences) {
        expect(duplication.duplicateLineNumbers.some((line) => startLine <= line && line <= endLine)).toBe(true);
      }
    });
  }

  it('reports the exact duplicated lines of the renamed pair, excluding the comment and blank lines', () => {
    const metrics = measureCode(readDuplicationFixture('clones.js'), { language: 'javascript' });
    // Lines 2-13 and 15-26 hold the two copies; the leading comment and the tables are not counted.
    expect(metrics.duplication.duplicateLineNumbers).toEqual([
      ...Array.from({ length: 12 }, (_, index) => 2 + index),
      ...Array.from({ length: 12 }, (_, index) => 15 + index),
    ]);
    expect(metrics.duplication.duplicateBlockGroups).toEqual([
      [
        { startLine: 2, endLine: 13, lineNumbers: [2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13], tokenCount: 65 },
        { startLine: 15, endLine: 26, lineNumbers: [15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26], tokenCount: 65 },
      ],
    ]);
  });
});

/** The fixture with every top-level function except `keep` blanked out (scaffolding retained). */
function isolateFunction(code: string, language: LanguageName, keep: RegExp): string {
  const functions = measureCode(code, { language }).functions;
  const kept = functions.find((fn) => keep.test(fn.name ?? ''));
  expect(kept, `no function matching ${keep} in the ${language} fixture`).toBeDefined();
  const lines = code.split('\n');
  for (const fn of functions) {
    const nestedInKept = kept !== undefined && fn.startLine >= kept.startLine && fn.endLine <= kept.endLine;
    if (fn === kept || nestedInKept) {
      continue;
    }
    for (let line = fn.startLine; line <= fn.endLine; line += 1) {
      lines[line - 1] = '';
    }
  }
  return lines.join('\n');
}

describe('duplication: cross-file clones in every language', () => {
  // The two renamed copies of each clone pair are isolated into two files (each keeps the
  // fixture's imports/class scaffolding but only one of the functions), so the cross-file matcher
  // must find exactly that one pair. The JSX/TSX fixtures hold two pairs (the logic clone and the
  // markup clone), each exercised on its own.
  for (const { file, language } of fixtureExpectations) {
    const pairs: [RegExp, RegExp][] = [[/summarize_?orders/iu, /summarize_?refunds/iu]];
    if (language === 'jsx' || language === 'tsx') {
      pairs.push([/^OrderCard$/u, /^RefundCard$/u]);
    }
    for (const [keepFirst, keepSecond] of pairs) {
      it(`matches the renamed copy of ${keepFirst.source} across files in ${language}`, () => {
        const code = readDuplicationFixture(file);
        const first = isolateFunction(code, language, keepFirst);
        const second = isolateFunction(code, language, keepSecond);
        expect(first).not.toBe(second);

        const metrics = measureCrossFileDuplication([
          { file: 'a', ...collectCrossFileDuplicationFileData(first, { language }) },
          { file: 'b', ...collectCrossFileDuplicationFileData(second, { language }) },
        ]);

        expect(metrics.groups.map((group) => group.files)).toEqual([['a', 'b']]);
        expect(metrics.duplicateBlockCount).toBe(1);
        expect(Object.keys(metrics.duplicateLineNumbersByFile).toSorted()).toEqual(['a', 'b']);
      });
    }
  }
});

/** Three statement runs, so files can share overlapping halves of one function body. */
const straddleRuns = {
  first: '  const alpha = compute(seed, base);\n  const beta = combine(alpha, seed);\n  report(alpha, beta);\n',
  middle: '  const gamma = alpha * beta + 3;\n  const delta = gamma - beta;\n  log("mid", gamma, delta);\n',
  last: '  const epsilon = delta / 2;\n  const zeta = epsilon + gamma;\n  log("end", epsilon, zeta);\n',
};

const straddleFile = (name: string, body: string): string => `function ${name}(seed, base) {\n${body}}\n`;

/** A second function that makes two files whole-file clones, larger than the block a third file copies. */
const arithmetic = (name: string): string =>
  `function ${name}(a, b) {\n  const x = a + b;\n  const y = a * b;\n  const z = x - y;\n  const w = x * y - z;\n  const v = [x, y, z, w].map((n) => n * 2);\n  const u = v.filter((n) => n > a);\n  return [x, y, z, w, v, u, a, b];\n}\n`;

describe('duplication: cross-file grouping and reporting', () => {
  it('groups three files sharing one clone and orders groups by size', () => {
    // a.js and c.js additionally share a small statement run, separated from the big clone by a
    // statement unique to each file so the two files do not match as a whole; gap merging is off
    // so the separator does not fuse the two groups into one gapped a/c group.
    const smallRun = embeddedRun('items', 'items');
    const metrics = measureCrossFileDuplication(
      [
        {
          file: 'a.js',
          ...collectCrossFileDuplicationFileData(`${midpointClone('alpha')}alpha(1);\n${smallRun}`, {
            language: 'javascript',
          }),
        },
        { file: 'b.js', ...collectCrossFileDuplicationFileData(midpointClone('beta'), { language: 'javascript' }) },
        {
          file: 'c.js',
          ...collectCrossFileDuplicationFileData(`${midpointClone('gamma')}gamma(1, 2);\n${smallRun}`, {
            language: 'javascript',
          }),
        },
      ],
      { maxGapTokens: 0 }
    );

    expect(metrics.groups).toHaveLength(2);
    // The larger (three-file) group comes first; the small run pairs only a.js and c.js.
    expect(metrics.groups.map((group) => group.files)).toEqual([
      ['a.js', 'b.js', 'c.js'],
      ['a.js', 'c.js'],
    ]);
    expect(metrics.groups[0]?.tokenCount ?? 0).toBeGreaterThan(metrics.groups[1]?.tokenCount ?? 0);
    expect(metrics.groups[0]?.occurrences.map(({ file }) => file)).toEqual(['a.js', 'b.js', 'c.js']);
    // Two redundant copies of the big clone plus one of the small run.
    expect(metrics.duplicateBlockCount).toBe(3);
    expect(metrics.duplicateBlockGroupCountByFile).toEqual({ 'a.js': 2, 'b.js': 1, 'c.js': 2 });
  });

  // a.js and b.js are whole-file clones; c.js copies only their first function. The two copies
  // nested inside the larger clone stay with c.js's group instead of being dropped as overlaps, and
  // only c.js's copy adds to the block count (the nested ones are counted by the larger group).
  // Whichever group the coverage ranking visits first (the 2-copy whole file when the second
  // function is large, the 3-copy block when it is small), both groups are reported.
  for (const [size, extra] of [
    ['large', arithmetic],
    ['small', (name: string): string => `function ${name}(a) {\n  return a + 1;\n}\n`],
  ] as const) {
    it(`reports a third file copying a block nested in a larger clone (${size} enclosing clone)`, () => {
      expectNestedThirdCopy(extra);
    });
  }

  // The inner block group ranks above the whole-file group by coverage (four copies against two),
  // so the whole-file clone is kept after the region it encloses. Both must still be reported: the
  // block copies in a.js and b.js are nested in the whole-file clone, and c.js and d.js, which
  // share only that block, keep it as a four-file group.
  it('reports both an enclosing whole-file clone and the inner block a third and fourth file share', () => {
    const metrics = measureCrossFileDuplication([
      {
        file: 'a.js',
        ...collectCrossFileDuplicationFileData(midpointClone('alpha') + arithmetic('alphaX'), {
          language: 'javascript',
        }),
      },
      {
        file: 'b.js',
        ...collectCrossFileDuplicationFileData(midpointClone('beta') + arithmetic('betaX'), { language: 'javascript' }),
      },
      {
        file: 'c.js',
        ...collectCrossFileDuplicationFileData(
          `class Holder { constructor() { this.value = 1; } }\n${midpointClone('gamma')}`,
          {
            language: 'javascript',
          }
        ),
      },
      {
        file: 'd.js',
        ...collectCrossFileDuplicationFileData(`while (ready) { poll(); }\n${midpointClone('delta')}`, {
          language: 'javascript',
        }),
      },
    ]);

    expect(metrics.groups.map((group) => group.files)).toEqual([
      ['a.js', 'b.js'],
      ['a.js', 'b.js', 'c.js', 'd.js'],
    ]);
    // One redundant whole-file copy plus the two copies of the block that no larger group covers.
    expect(metrics.duplicateBlockCount).toBe(3);
    expect(metrics.duplicateBlockGroupCountByFile).toEqual({ 'a.js': 2, 'b.js': 2, 'c.js': 1, 'd.js': 1 });
  });

  // a.js and b.js hold all three runs, c.js and e.js the first two, and d.js the last two. The
  // first-two region is kept before the whole-file clone that encloses it, and the last-two region
  // then lies inside that clone while straddling the region it swallowed: it must be reported as a
  // nested copy, which only holds while an enclosing candidate replaces the regions it absorbs.
  it('reports a region straddling one the enclosing clone already absorbed', () => {
    const { first, middle, last } = straddleRuns;
    const metrics = measureCrossFileDuplication(
      [
        { file: 'a.js', code: straddleFile('a', first + middle + last) },
        { file: 'b.js', code: straddleFile('b', first + middle + last) },
        { file: 'c.js', code: straddleFile('c', `${first}${middle}  finish(1);\n`) },
        { file: 'd.js', code: straddleFile('d', `  begin(2);\n${middle}${last}`) },
        { file: 'e.js', code: straddleFile('e', `${first}${middle}  finish(3);\n`) },
      ].map(({ file, code }) => ({ file, ...collectCrossFileDuplicationFileData(code, { language: 'javascript' }) })),
      { maxGapTokens: 0 }
    );

    expect(metrics.groups.map((group) => group.files)).toEqual([
      ['a.js', 'b.js'],
      ['c.js', 'e.js'],
      ['a.js', 'b.js', 'd.js'],
    ]);
    expect(metrics.duplicateBlockCount).toBe(3);
  });

  it('handles empty files and files without candidates', () => {
    const metrics = measureCrossFileDuplication([
      { file: 'empty.js', ...collectCrossFileDuplicationFileData('', { language: 'javascript' }) },
      { file: 'tiny.js', ...collectCrossFileDuplicationFileData('export const x = 1;\n', { language: 'javascript' }) },
      { file: 'a.js', ...collectCrossFileDuplicationFileData(midpointClone('alpha'), { language: 'javascript' }) },
    ]);
    expect(metrics).toEqual({
      duplicateBlockCount: 0,
      duplicateBlockGroupCountByFile: {},
      duplicateLineNumbersByFile: {},
      groups: [],
    });
  });

  it('excludes comment and blank lines inside a cross-file occurrence from its line numbers', () => {
    const commented = midpointClone('alpha').replace('  let count = 0;', '  // note\n\n  let count = 0;');
    const metrics = measureCrossFileDuplication([
      { file: 'a.js', ...collectCrossFileDuplicationFileData(commented, { language: 'javascript' }) },
      { file: 'b.js', ...collectCrossFileDuplicationFileData(midpointClone('beta'), { language: 'javascript' }) },
    ]);
    const occurrence = metrics.groups[0]?.occurrences.find(({ file }) => file === 'a.js');
    const lines = metrics.duplicateLineNumbersByFile['a.js'] ?? [];
    const commentLine = commented.split('\n').findIndex((line) => line.includes('// note')) + 1;
    expect(occurrence?.startLine ?? 0).toBeLessThan(commentLine);
    expect(occurrence?.endLine ?? 0).toBeGreaterThan(commentLine + 1);
    expect(lines).not.toContain(commentLine);
    expect(lines).not.toContain(commentLine + 1);
    // The counted lines are exactly the occurrence span minus the two non-code lines.
    expect(lines).toHaveLength((occurrence?.endLine ?? 0) - (occurrence?.startLine ?? 0) + 1 - 2);
  });
});

const loopStatement = (n: number): string => `  while (v.next(${n})) {\n    total += weigh(v.current, ${n});\n  }\n`;
const branchStatement = (n: number): string =>
  `  if (v.count > ${n}) {\n    report(v.count - v.length, "${n}");\n  } else {\n    report(v.size + ${n});\n  }\n`;
const keysStatement = (n: number): string =>
  `  for (const key of Object.keys(v.map${n})) {\n    logger.debug(key, ${n});\n  }\n`;
const pushStatement = (n: number): string => `  v.list${n}.push({ id: ${n}, name: "n${n}", value: v.value * ${n} });\n`;
const mapStatement = (n: number): string => `  const m${n} = new Map(v.items${n}.map((item) => [item.id, item]));\n`;

const javaMethod = (name: string): string =>
  `  int ${name}(int[] xs) {\n    int total = 0;\n    int count = 0;\n    for (int x : xs) {\n      if (x > 0) {\n        total += x;\n        count += 1;\n      }\n    }\n    return count == 0 ? 0 : total / count;\n  }\n`;

function measureJavaScriptFiles(
  sources: Record<string, string>,
  duplication?: DuplicationOptions
): CrossFileDuplicationMetrics {
  return measureCrossFileDuplication(
    Object.entries(sources).map(([file, code]) => ({
      file,
      ...collectCrossFileDuplicationFileData(code, { language: 'javascript', duplication }),
    })),
    duplication
  );
}

describe('duplication: cross-file near-miss (Type-3) clones', () => {
  // The copies differ in a member name, an operator, and scattered renames, so no exact fragment
  // reaches minTokens: only the similarity pipeline can pair them.
  const first = scatteredEditClone('totalPrice', 'item', 'price', '+=');
  const second = scatteredEditClone('totalWeight', 'row', 'weight', '-=');

  it('detects a scattered-edit copy across files that the exact pipeline misses', () => {
    const metrics = measureJavaScriptFiles({ 'a.js': first, 'b.js': second });

    expect(metrics.groups.map((group) => group.files)).toEqual([['a.js', 'b.js']]);
    expect(metrics.duplicateBlockCount).toBe(1);
    // Each occurrence spans its whole function body, edited tokens included.
    for (const occurrence of metrics.groups[0]?.occurrences ?? []) {
      expect(occurrence.endLine - occurrence.startLine).toBeGreaterThan(10);
    }
    expect(metrics.duplicateLineNumbersByFile['a.js']?.length).toBeGreaterThan(10);
  });

  it('reports exact matches only when minSimilarityPercent is 100', () => {
    expect(measureJavaScriptFiles({ 'a.js': first, 'b.js': second }, { minSimilarityPercent: 100 }).groups).toEqual([]);
  });

  it('does not pair same-skeleton functions calling entirely different APIs across files', () => {
    const metrics = measureJavaScriptFiles({
      'a.js': callRunClone('One', 'parse', 'persist', 'record', 'ctx'),
      'b.js': callRunClone('Two', 'connect', 'upload', 'asset', 'session'),
    });

    expect(metrics.groups).toEqual([]);
  });

  it('links an edited third copy to an exact cross-file pair without recounting the pair', () => {
    const metrics = measureJavaScriptFiles({ 'a.js': first, 'b.js': first, 'c.js': second });

    // The copies are listed once: the near-miss group takes over the exact pair it extends.
    expect(metrics.groups.map((group) => group.files)).toEqual([['a.js', 'b.js', 'c.js']]);
    // One redundant copy each: b.js duplicating a.js exactly, and c.js duplicating it with edits.
    expect(metrics.duplicateBlockCount).toBe(2);
    expect(metrics.duplicateLineNumbersByFile['c.js']?.length).toBeGreaterThan(10);
  });

  it('does not recount the copies a larger exact group still counts when their group is taken over', () => {
    // Two identical long functions, an exact copy of their first half, and an edited copy of it:
    // the long pair keeps counting the halves nested in it, in one file as in four.
    const half = `  let total = 0;\n  let count = 0;\n  for (const item of items) {\n    if (item.status === 'paid') {\n      total = total + item.amount;\n      count = count + 1;\n    }\n  }\n  report(total, count);\n`;
    const rest = `  const prepared = prepare(items);\n  const table = new Map();\n  let pending = prepared.records;\n  while (pending.length) {\n    const row = pending.shift();\n    table.set(row.key, row.value);\n    log(row.key, table.size);\n  }\n  return table;\n`;
    const functions = [
      `function a(items) {\n${half}${rest}}\n`,
      `function b(items) {\n${half}${rest}}\n`,
      `function c(items) {\n${half}}\n`,
      `function d(items) {\n${half.replace('total + item.amount', 'total - item.amount')}}\n`,
    ];
    const duplication = { minSimilarityPercent: 80, maxGapTokens: 0 };

    const across = measureJavaScriptFiles(
      Object.fromEntries(functions.map((code, index) => [`${index}.js`, code])),
      duplication
    );
    expect(across.duplicateBlockCount).toBe(3);
    expect(
      measureCode(functions.join(''), { language: 'javascript', duplication }).duplication.duplicateBlockCount
    ).toBe(3);
  });

  it('counts whole copies that hold a run a smaller group left in place repeats', () => {
    // a and b hold the run twice, c is their edited partner, and d repeats only the run. The run's
    // group stays in place and counts its three repeats; it encloses no function, so the functions
    // count their two redundant copies as well.
    const run = prefixHalf.replaceAll('let ', 'var ');
    const tail = suffixHalf.replaceAll('let ', 'var ');
    const functions = [
      `function a(items) {${run}  report(total);${tail.replace('  return', `${run.slice(1)}  return`)}}\n`,
      `function b(items) {${run}${run.slice(1)}  report(total);${tail}}\n`,
      `function c(items) {${run.replaceAll(' + ', ' - ')}  while (items.length) { items.pop(); }${tail}}\n`,
      `function d(items) {${run}  return total * count;\n}\n`,
    ];

    const across = measureJavaScriptFiles(Object.fromEntries(functions.map((code, index) => [`${index}.js`, code])));
    expect(across.groups.map((group) => group.occurrences.length).toSorted((left, right) => left - right)).toEqual([
      3, 5,
    ]);
    expect(across.duplicateBlockCount).toBe(5);
  });

  it('clusters copies in three files into one group', () => {
    const third = scatteredEditClone('totalVolume', 'box', 'volume', '+=');
    const metrics = measureJavaScriptFiles({ 'a.js': first, 'b.js': second, 'c.js': third });

    expect(metrics.groups.map((group) => group.files)).toEqual([['a.js', 'b.js', 'c.js']]);
    expect(metrics.duplicateBlockCount).toBe(2);
  });
});

describe('duplication: within-file statement runs and containers', () => {
  it('detects a repeated statement run embedded in two functions with different surroundings', () => {
    const code =
      `function alpha(items) {\n${surroundingsA}${embeddedRun('items', 'items')}}\n` +
      `function beta(rows) {\n${surroundingsB}${embeddedRun('rows', 'rows')}}\n`;
    const metrics = measureCode(code, { language: 'javascript' });

    expect(metrics.duplication.duplicateBlockGroupCount).toBe(1);
    // The matched region is the embedded run, not either whole function.
    expect(metrics.duplication.duplicateBlockGroups).toEqual([
      [
        { startLine: 5, endLine: 12, lineNumbers: [5, 6, 7, 8, 9, 10, 11, 12], tokenCount: 54 },
        { startLine: 22, endLine: 29, lineNumbers: [22, 23, 24, 25, 26, 27, 28, 29], tokenCount: 54 },
      ],
    ]);
    expect(metrics.duplication.duplicateLineNumbers).toEqual([
      5, 6, 7, 8, 9, 10, 11, 12, 22, 23, 24, 25, 26, 27, 28, 29,
    ]);
  });

  it('lists a run standing on its own with its copies inside two identical functions', () => {
    // alpha and beta are identical, and gamma shares only their leading run: its surroundings keep
    // it from being a copy of them as a whole. The copies of the run inside alpha and beta lie in
    // the clone the two form; gamma's copy is still listed with them and counts its lines, as many
    // as when the functions stand in three files, with and without near-miss detection.
    const functions = [
      `function alpha(items) {${embeddedRun('items', 'items')}${surroundingsA}\n}\n`,
      `function beta(items) {${embeddedRun('items', 'items')}${surroundingsA}\n}\n`,
      `function gamma(rows) {${embeddedRun('rows', 'rows')}${surroundingsB}\n}\n`,
    ];
    const code = functions.join('');
    const gammaFirstLine = code.slice(0, code.indexOf('function gamma')).split('\n').length;

    for (const duplication of [undefined, { minSimilarityPercent: 100, maxGapTokens: 0 }]) {
      const across = measureJavaScriptFiles(
        Object.fromEntries(functions.map((source, index) => [`${index}.js`, source])),
        duplication
      );
      const within = measureCode(code, { language: 'javascript', duplication }).duplication;

      expect(within.duplicateBlockGroups.map((group) => group.length)).toEqual([2, 3]);
      const acrossLineCount = across.duplicateLineNumbersByFile['2.js']?.length;
      expect(acrossLineCount).toBeGreaterThanOrEqual(8);
      expect(within.duplicateLineNumbers.filter((line) => line >= gammaFirstLine)).toHaveLength(acrossLineCount ?? 0);
      // beta duplicates alpha, and gamma the run; the copies of the run in alpha and beta are
      // counted with those functions.
      expect(within.duplicateBlockCount).toBe(2);
      expect(across.duplicateBlockCount).toBe(2);
    }
  });

  it('keeps a clone that a longer clone enclosing another kept clone merely overlaps', () => {
    // The three functions share the leading statements of alpha, and alpha and gamma share the run
    // too. alpha and beta also match two lines into the run, which beta edits after them: that
    // longer clone encloses the copies of the leading statements and overlaps the run, and must
    // not take the place of the run's clone.
    const leading = `${surroundingsB.replaceAll('rows', 'items')}\n`;
    const functions = [
      `function alpha(items) {\n${leading}${overlappingRun(false)}}\n`,
      `function beta(items) {\n${leading}${overlappingRun(true)}}\n`,
      `function gamma(items) {\n${overlappingRun(false)}${leading}}\n`,
    ];
    const duplication = { minSimilarityPercent: 100, maxGapTokens: 0 };

    const within = measureCode(functions.join(''), { language: 'javascript', duplication }).duplication;
    expect(
      within.duplicateBlockGroups.map((group) => group.map(({ startLine, endLine }) => [startLine, endLine]))
    ).toEqual([
      [
        [2, 8],
        [19, 25],
        [44, 50],
      ],
      [
        [9, 16],
        [36, 43],
      ],
    ]);
    const across = measureJavaScriptFiles(
      Object.fromEntries(functions.map((source, index) => [`${index}.js`, source])),
      duplication
    );
    expect(across.duplicateLineNumbersByFile['2.js']).toHaveLength(15);
  });

  it('lists a run whose copies straddle a smaller clone inside two identical functions', () => {
    // beta and gamma are identical (s0 s1 s2 s3); alpha holds s0 s1 s2 and s1 s2 s3, each standing
    // on its own. The copies of the second run are kept first, those of the first run in beta and
    // gamma straddle them, and only then does the clone of the two functions enclose them all:
    // the first run is still listed, and alpha counts as many lines as in a file of its own.
    const s0 = `  for (const key of Object.keys(v.map0)) {\n    logger.debug(key, 0);\n  }\n`;
    const s1 = `  const a1 = compute(v, seed1);\n`;
    const s2 = `  v.list2.push({ id: 2, name: "n2", value: v.value * 2 });\n`;
    const s3 = `  const m3 = new Map(v.items3.map((item) => [item.id, item]));\n`;
    const functions = [
      `function alpha(v) {\n  switch (v.kind7) {\n    case 7:\n      return v.a;\n    default:\n      break;\n  }\n${s0}${s1}${s2}  try {\n    flush(v, 4);\n  } catch (error) {\n    recover(error, "4");\n  }\n${s1}${s2}${s3}  audit.record(v.size, Date.now(), "8");\n}\n`,
      `function beta(v) {\n${s0}${s1}${s2}${s3}}\n`,
      `function gamma(v) {\n${s0}${s1}${s2}${s3}}\n`,
    ];

    const within = measureCode(functions.join(''), { language: 'javascript' }).duplication;
    const across = measureJavaScriptFiles(
      Object.fromEntries(functions.map((source, index) => [`${index}.js`, source]))
    );

    expect(within.duplicateBlockGroups.map((group) => group.map(({ startLine }) => startLine))).toEqual([
      [8, 24, 32],
      [18, 27, 35],
      [23, 31],
    ]);
    expect(within.duplicateLineNumbers.filter((line) => line <= 22)).toHaveLength(8);
    expect(across.duplicateLineNumbersByFile['0.js']).toHaveLength(8);
  });

  it('keeps a clone enclosing kept copies when a group that fails anyway overlaps it', () => {
    // f1 and f3 are identical; f0 and f2 share a run with them and, between themselves, also the
    // `while` statement before it (lines 8-24 and 60-76). A two-statement candidate ending inside
    // that clone in f2 is kept first although its group has no other copy left; it must not cost
    // the clone of f0 and f2, which is shed before it otherwise.
    const run = `${keysStatement(0)}  switch (v.kind1) {\n    case 1:\n      return v.a;\n    default:\n      break;\n  }\n${branchStatement(2)}`;
    const identical = `${branchStatement(3)}${mapStatement(4)}${mapStatement(5)}${run}${pushStatement(6)}${pushStatement(7)}`;
    const functions = [
      `function f0(v) {\n${loopStatement(13)}${keysStatement(14)}${loopStatement(15)}${run}  const a16 = compute(v, seed16);\n  notify(v.length, ratio * 17, Math.max(big, small17));\n}\n`,
      `function f1(v) {\n${identical}}\n`,
      `function f2(v) {\n${pushStatement(8)}${branchStatement(9)}${loopStatement(10)}${run}${loopStatement(11)}  audit.record(v.size, Date.now(), "12");\n}\n`,
      `function f3(v) {\n${identical}}\n`,
    ];

    const within = measureCode(functions.join(''), { language: 'javascript' }).duplication;
    const across = measureJavaScriptFiles(
      Object.fromEntries(functions.map((source, index) => [`${index}.js`, source]))
    );

    expect(
      within.duplicateBlockGroups.map((group) => group.map(({ startLine, endLine }) => [startLine, endLine]))
    ).toEqual([
      [
        [8, 24],
        [60, 76],
      ],
      [
        [28, 52],
        [82, 106],
      ],
    ]);
    expect(within.duplicateLineNumbers.filter((line) => line <= 27)).toHaveLength(17);
    expect(across.duplicateLineNumbersByFile['0.js']).toHaveLength(17);
  });

  it('does not report a homogeneous run of identically shaped statements as a clone', () => {
    // Thirty identical statements could be split into two "copies" of fifteen; a window whose
    // statements all share one shape is a preamble, not copy-paste.
    const homogeneous = Array.from({ length: 30 }, () => 'counter += 1;').join('\n');
    expect(measureCode(homogeneous, { language: 'javascript' }).duplication.duplicateBlockGroupCount).toBe(0);
  });

  it('detects clones between methods of one class in class-based languages', () => {
    const java = `class A {\n${javaMethod('alpha')}${javaMethod('beta')}}\n`;
    const csharp = java.replaceAll('for (int x : xs)', 'foreach (int x in xs)');
    expect(measureCode(java, { language: 'java' }).duplication.duplicateBlockGroupCount).toBe(1);
    expect(measureCode(csharp, { language: 'csharp' }).duplication.duplicateBlockGroupCount).toBe(1);
  });
});

describe('duplication: dependency declarations', () => {
  // Each block is far above the 10-token minimum used here, so any of its declarations that still
  // produced tokens would match across the two files.
  const dependencyBlocks: [LanguageName, string][] = [
    [
      'typescript',
      "import { a, b, c } from './alpha';\nimport type { G, H } from './gamma';\nimport x = require('x');\nexport { d, e } from './delta';\nconst { p, q } = require('p');\nconst r = require('r').s;\n",
    ],
    [
      'javascript',
      "require('./setup');\nrequire('./polyfill');\nmodule.exports = require('./impl');\nexports.helper = require('./helper').helper;\nvar legacy = require('legacy');\n",
    ],
    ['python', 'import os\nimport sys\nfrom a.b import c, d, e\nfrom __future__ import annotations\n'],
    ['go', 'package main\n\nimport (\n\t"fmt"\n\t"os"\n\t"strings"\n)\n'],
    ['rust', 'use std::collections::HashMap;\nuse std::io::{self, Read};\nmod parser;\nextern crate alloc;\n'],
    ['java', 'package a.b.c;\nimport java.util.List;\nimport java.util.Map;\nimport static java.lang.Math.max;\n'],
    ['kotlin', 'package a.b.c\nimport x.y.Z\nimport q.r.S\nimport w.*\nimport t.u.V as W\n'],
    ['csharp', 'using System;\nusing System.Collections.Generic;\nusing static System.Math;\nusing L = System.Linq;\n'],
    [
      'c',
      '#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n#include <math.h>\n#include "a.h"\n#include "b.h"\n#include "c.h"\n',
    ],
    ['cpp', '#include <vector>\n#include <string>\nusing std::vector;\nusing std::string;\nusing namespace std;\n'],
    [
      'ruby',
      "require 'json'\nrequire 'set'\nrequire 'time'\nrequire 'yaml'\nrequire_relative 'a/b'\nrequire_relative 'c/d'\nrequire_relative 'e/f'\n",
    ],
  ];

  it.each(dependencyBlocks)('never forms a clone from %s dependency declarations', (language, block) => {
    const options = { language, duplication: { minTokens: 10 } };
    const files = ['first', 'second'].map((file) => ({
      file,
      ...collectCrossFileDuplicationFileData(block, options),
    }));
    expect(measureCrossFileDuplication(files, options.duplication).groups).toStrictEqual([]);
  });
});

/** One function per entry, rewriting the statements at the given positions: the fewer positions two differ in, the closer they are. */
function rewrittenCopies(rewritten: number[][]): string[] {
  return rewritten.map(
    (positions, index) =>
      `function f${index}(input) {\nconst state = input; const audit = input; const logger = input;\n${Array.from(
        { length: 25 },
        (_, position) =>
          positions.includes(position)
            ? '  throw new Error("bad");'
            : `  state.value = Math.min(state.value * ${position + 1}, state.limit) + Math.abs(state.offset);`
      ).join('\n')}\nreturn input;\n}\n`
  );
}

/** Per copy, the lines it counts when the copies stand in one file in the given order. */
function countWithinFile(copies: string[], minTokens: number, order: number[]): (number | undefined)[] {
  const { duplicateBlockGroups } = measureCode(order.map((index) => copies[index]).join(''), {
    language: 'javascript',
    duplication: { minTokens, maxGapTokens: 0 },
  }).duplication;
  expect(duplicateBlockGroups).toHaveLength(1);
  const counts = duplicateBlockGroups[0]?.map((occurrence) => occurrence.lineNumbers.length) ?? [];
  return order.map((_, index) => counts[order.indexOf(index)]);
}

/** Per copy, the lines it counts when the copies are files passed in the given order. */
function countAcrossFiles(copies: string[], minTokens: number, order: number[]): (number | undefined)[] {
  const duplication = { minTokens, maxGapTokens: 0 };
  const { groups } = measureCrossFileDuplication(
    order.map((index) => ({
      file: `${index}.js`,
      ...collectCrossFileDuplicationFileData(copies[index] ?? '', { language: 'javascript', duplication }),
    })),
    duplication
  );
  expect(groups).toHaveLength(1);
  return order.map(
    (_, index) => groups[0]?.occurrences.find((occurrence) => occurrence.file === `${index}.js`)?.lineNumbers?.length
  );
}

/** A long declaration whose sixteen terms differ from those of every other position. */
function wideStatement(position: number): string {
  return `  const value${position} = ${Array.from(
    { length: 16 },
    (_, term) => `${term === 0 ? '' : `${['+', '-', '*'][term % 3]} `}fn${term}(items, ${(position * 17 + term) % 97})`
  ).join(' ')};\n`;
}

/** Six declarations no other variant or tag shares the shape of. */
function unsharedStatements(tag: string, variant: number): string {
  return Array.from(
    { length: 6 },
    (_, index) =>
      `  const ${tag}${index} = ${Array.from(
        { length: 1 + ((index + variant * 2) % 4) },
        (__, term) =>
          `${term === 0 ? '' : ` ${['+', '*', '-'][(term + variant) % 3]} `}${tag}${index}x${term}(incoming${term})`
      ).join('')};\n`
  ).join('');
}
