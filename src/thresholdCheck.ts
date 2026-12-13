import assert from 'node:assert';

import type { AllowDirective, AllowDirectives } from './allowDirectives.js';
import type {
  CrossFileDuplicateBlockGroup,
  CrossFileDuplicateOccurrence,
  CrossFileDuplicationMetrics,
} from './crossFileDuplication.js';
import type { LineHunk } from './git.js';
import {
  duplicationThreshold,
  fileThresholds,
  functionThresholds,
  type Level,
  levels,
  type LimitsByLevel,
  type TestShare,
  testShareThreshold,
  type Threshold,
} from './thresholds.js';
import type { CodeMetrics, CognitiveBlock, DirectiveCondition, FunctionMetrics } from './types.js';

/** A measured file to check, under the path cross-file duplication knows it by. */
export interface CheckedFile {
  file: string;
  metrics: CodeMetrics;
  /** The change to the file; when set, only what the change touches is checked. */
  hunks?: readonly LineHunk[];
  allowDirectives?: AllowDirectives;
}

/** The duplication of the measured files, in which duplicated blocks and their copies are found. */
export interface CheckedDuplication {
  crossFile?: CrossFileDuplicationMetrics;
  /** The detection's `minSimilarityPercent`, the share of a block a copy of it holds at least. */
  minSimilarityPercent: number;
}

export interface ExceededLimit {
  metric: string;
  /** What reports call the metric (`cognitive complexity`, `duplicated lines`). */
  label: string;
  value: number;
  /** The most severe level whose limit the value violates. */
  level: Level;
  /** That level's limit: the value is allowed up to it; a duplicated block is allowed below it. */
  limit: number;
  /** The conditional directives, and whether each is satisfied, of the preprocessor configuration that yields the value. */
  configuration?: DirectiveCondition[];
}

export interface BlockLocation {
  file: string;
  startLine: number;
  endLine: number;
}

/** One copy of a clone group. */
interface CloneOccurrence extends BlockLocation {
  /**
   * Its code lines matched in another copy, whose number is the length of a duplicated block. Its
   * line span would also count the lines the copies do not share.
   */
  lineNumbers: readonly number[];
  tokenCount: number;
}

/** A violation of a threshold of the whole checked project, which no line of code locates. */
export interface ProjectViolation extends TestShare {
  kind: 'project';
  /** The checked directory, repository-relative, `.` for the root. */
  file: string;
  level: Level;
  exceeded: ExceededLimit[];
  /** The test NCSS above the strictest limit: what a whole project deletes or merges to clear it. */
  excessTestNcss: number;
}

export type Violation = CodeViolation | ProjectViolation;

export interface CodeViolation extends BlockLocation {
  kind: 'function' | 'file' | 'duplication';
  /** The most severe level among `exceeded`. */
  level: Level;
  /** The function's name, qualified with the class it is a member of, for kind `function`. */
  name?: string;
  exceeded: ExceededLimit[];
  /**
   * The parts adding the most to the cognitive complexity, largest first, for a function that
   * exceeds a limit of it and has such parts: operator sequences and jumps outside any branching
   * construct add to the complexity without being one.
   */
  largestBlocks?: CognitiveBlock[];
  /** The other copies of the block, most matched tokens first, for kind `duplication`. */
  partners?: BlockLocation[];
}

export interface LocatedDirectiveProblem {
  file: string;
  line: number;
  message: string;
}

export interface CheckResult {
  violations: CodeViolation[];
  checkedFunctionCount: number;
  /** The exceeded limits a directive allowed, which `violations` leaves out. */
  allowedLimitCount: number;
  /** Errors, ordered by path, then line. */
  directiveProblems: LocatedDirectiveProblem[];
}

/**
 * The limits `exceeded` keeps: those no directive `covers` allows. With `isReported` false, the
 * limits are only recorded as covered by those directives, and none is allowed.
 */
type Allow = (
  exceeded: ExceededLimit[],
  covers: (directive: AllowDirective) => boolean,
  isReported?: boolean
) => ExceededLimit[];

const violationKinds: readonly CodeViolation['kind'][] = ['file', 'function', 'duplication'];

const cognitiveComplexityMetric = 'functionCognitiveComplexity';

const nestedInclusiveMetrics = new Set(
  functionThresholds
    .filter(({ includesNestedFunctions }) => includesNestedFunctions)
    .map((threshold) => threshold.metric)
);

/**
 * Every limit the files exceed and no directive allows, errors first, then ordered by path, then
 * line.
 */
export function checkThresholds(
  files: readonly CheckedFile[],
  duplication: CheckedDuplication,
  limitsOf: (file: string) => LimitsByLevel
): CheckResult {
  const crossFileGroupsByFile = indexGroupsByFile(duplication.crossFile, new Set(files.map(({ file }) => file)));
  const violations: CodeViolation[] = [];
  const directiveProblems: LocatedDirectiveProblem[] = [];
  let checkedFunctionCount = 0;
  let allowedLimitCount = 0;
  for (const changedFile of files) {
    const checkedFile = { ...changedFile, hunks: expandHunks(changedFile) };
    const limits = limitsOf(checkedFile.file);
    const crossFileGroups = crossFileGroupsByFile.get(checkedFile.file) ?? [];
    const directives = checkedFile.allowDirectives?.directives ?? [];
    const applied = new Set<AllowDirective>();
    const checked = checkFile(
      checkedFile,
      crossFileGroups,
      limits,
      duplication,
      createAllow(directives, applied, () => allowedLimitCount++)
    );
    violations.push(...checked.violations);
    checkedFunctionCount += checked.checkedFunctionCount;
    // What the change does not touch may exceed a directive's limit too, so whether one applies is
    // decided on the whole file.
    if (checkedFile.hunks && directives.length > 0) {
      checkFile(
        { ...checkedFile, hunks: undefined },
        crossFileGroups,
        limits,
        duplication,
        createAllow(directives, applied, () => {})
      );
    }
    directiveProblems.push(...collectDirectiveProblems(checkedFile, applied));
  }
  return {
    violations: violations.toSorted(compareViolations),
    checkedFunctionCount,
    allowedLimitCount,
    directiveProblems: directiveProblems.toSorted(
      (left, right) => compareStrings(left.file, right.file) || left.line - right.line
    ),
  };
}

/**
 * The violation of the test share limit, if any. A project without production code has nothing to
 * compare.
 */
export function checkTestShare(share: TestShare, file: string, limits: LimitsByLevel): ProjectViolation | undefined {
  if (share.productionNcss === 0) {
    return undefined;
  }
  const [exceededLimit] = findExceeded(testShareThreshold, share, limits, (value, limit) => value > limit);
  if (exceededLimit === undefined) {
    return undefined;
  }
  return {
    kind: 'project',
    file,
    level: exceededLimit.level,
    exceeded: [exceededLimit],
    ...share,
    excessTestNcss: share.testNcss - allowedTestNcss(share, limits),
  };
}

/**
 * The most test NCSS the production NCSS admits under every level's limit, found with the
 * comparison that reports the violation, so deleting the excess clears it at any level.
 */
function allowedTestNcss({ productionNcss }: TestShare, limits: LimitsByLevel): number {
  const violates = (testNcss: number): boolean =>
    findExceeded(testShareThreshold, { testNcss, productionNcss }, limits, (value, limit) => value > limit).length > 0;
  const strictest = Math.min(...levels.map((level) => limits[level][testShareThreshold.metric] as number));
  // The estimate is off by at most one either way from rounding.
  let allowed = Math.floor((productionNcss * strictest) / 100);
  while (allowed > 0 && violates(allowed)) {
    allowed -= 1;
  }
  while (!violates(allowed + 1)) {
    allowed += 1;
  }
  return allowed;
}

/**
 * The change's hunks or, when the change touches a directive (it changes or deletes lines of a
 * directive's attachment span, or deletes a directive), the whole
 * file: such a change may alter what any directive of the file allows.
 */
function expandHunks({ metrics, hunks, allowDirectives }: CheckedFile): readonly LineHunk[] | undefined {
  const touchesDirective = hunks?.some(
    (hunk) =>
      hunk.deletesDirective ||
      allowDirectives?.attachmentSpans.some(({ startLine, endLine, endsAtFunction }) =>
        // An edit of the function's first line touches the function itself, but a deletion right
        // above it lies between the function and its directive.
        touchesSpan(hunk, startLine, hunk.headCount > 0 && endsAtFunction ? endLine - 1 : endLine)
      )
  );
  return touchesDirective ? [{ headStart: 1, headCount: metrics.lines.total }] : hunks;
}

/**
 * Allows the warnings of the directives covering them, recording in `applied` each directive
 * covering an exceeded limit; one covering only errors, which it cannot allow, is applied too, so
 * the error is not reported twice.
 */
function createAllow(
  directives: readonly AllowDirective[],
  applied: Set<AllowDirective>,
  onAllowed: () => void
): Allow {
  return (exceeded, covers, isReported = true) =>
    exceeded.filter((limit) => {
      const applying = directives.filter((directive) => directive.metric === limit.metric && covers(directive));
      for (const directive of applying) applied.add(directive);
      const isAllowed = isReported && limit.level === 'warning' && applying.length > 0;
      if (isAllowed) onAllowed();
      return !isAllowed;
    });
}

function checkFile(
  checkedFile: CheckedFile,
  crossFileGroups: readonly CrossFileDuplicateBlockGroup[],
  limits: LimitsByLevel,
  duplication: CheckedDuplication,
  allow: Allow
): { violations: CodeViolation[]; checkedFunctionCount: number } {
  const { file, metrics, hunks } = checkedFile;
  const violations: CodeViolation[] = [];
  // A rename or a mode change lists the file as changed without touching any of its lines.
  const fileExceeded =
    hunks?.length === 0 ? [] : allow(collectExceeded(fileThresholds, metrics, limits), ({ target }) => !target);
  if (fileExceeded.length > 0) {
    violations.push(toViolation({ file, startLine: 1, endLine: metrics.lines.total }, 'file', fileExceeded));
  }
  const checkedFunctions = listCheckedFunctions(checkedFile);
  const exceedingFunctions = checkedFunctions
    .map((fn) => ({ fn, exceeded: collectExceeded(functionThresholds, fn, limits) }))
    .filter(({ exceeded }) => exceeded.length > 0);
  for (const { fn, exceeded } of exceedingFunctions) {
    const covers = ({ target }: AllowDirective): boolean => !target || target === fn || encloses(target, fn);
    const enclosingReported = exceeded.filter((limit) => isReportedByEnclosingFunction(limit, fn, exceedingFunctions));
    // A directive on `fn` still covers the limits its enclosing function reports.
    allow(enclosingReported, covers, false);
    const ownExceeded = allow(
      exceeded.filter((limit) => !enclosingReported.includes(limit)),
      covers
    );
    if (ownExceeded.length > 0) {
      violations.push(toFunctionViolation(file, fn, ownExceeded));
    }
  }
  violations.push(...collectDuplicationViolations(checkedFile, crossFileGroups, limits, duplication, allow));
  return { violations, checkedFunctionCount: checkedFunctions.length };
}

/**
 * The parse problems of the file's directives and each directive covering no exceeded limit; with
 * `hunks`, those whose line or covered code the change touches.
 */
function collectDirectiveProblems(
  { file, metrics, hunks, allowDirectives }: CheckedFile,
  applied: ReadonlySet<AllowDirective>
): LocatedDirectiveProblem[] {
  const isTouched = (startLine: number, endLine: number, endsByIndentation = false): boolean =>
    !hunks || hunks.some((hunk) => touchesSpan(hunk, startLine, endLine, endsByIndentation));
  const problems = (allowDirectives?.problems ?? []).filter(({ line }) => isTouched(line, line));
  for (const directive of allowDirectives?.directives ?? []) {
    const { line, metric, target } = directive;
    const isCoveredCodeTouched = target
      ? isTouched(line, target.endLine, isEndedByIndentation(metrics))
      : isTouched(1, metrics.lines.total);
    if (applied.has(directive) || !isCoveredCodeTouched) {
      continue;
    }
    const keyword = target ? 'code-gauge-allow' : 'code-gauge-allow-file';
    problems.push({ line, message: `${keyword} ${metric}: no ${metric} limit is exceeded; remove the directive` });
  }
  return problems.map((problem) => ({ file, ...problem }));
}

// The kind is compared before the end line because a file violation's end line is corrected after
// this ordering (to the last line that exists), and the order must not depend on that correction.
function compareViolations(left: CodeViolation, right: CodeViolation): number {
  return (
    levels.indexOf(right.level) - levels.indexOf(left.level) ||
    compareStrings(left.file, right.file) ||
    left.startLine - right.startLine ||
    violationKinds.indexOf(left.kind) - violationKinds.indexOf(right.kind) ||
    left.endLine - right.endLine
  );
}

/** The file's functions or, for a changed file, those the change touches. */
function listCheckedFunctions({ metrics, hunks }: CheckedFile): FunctionMetrics[] {
  const endsByIndentation = isEndedByIndentation(metrics);
  return hunks
    ? metrics.functions.filter((fn) =>
        hunks.some((hunk) => touchesSpan(hunk, fn.startLine, fn.endLine, endsByIndentation))
      )
    : metrics.functions;
}

/**
 * Whether a function enclosing `fn` exceeds the same limit with a value that covers `fn`, so
 * reporting it for `fn` too would count the same code twice. The enclosing value is at least that
 * of `fn` and both share the file's limits, so its level is never milder.
 */
function isReportedByEnclosingFunction(
  limit: ExceededLimit,
  fn: FunctionMetrics,
  exceedingFunctions: readonly { fn: FunctionMetrics; exceeded: ExceededLimit[] }[]
): boolean {
  if (!nestedInclusiveMetrics.has(limit.metric)) {
    return false;
  }
  return exceedingFunctions.some(
    (outer) => outer.fn !== fn && encloses(outer.fn, fn) && outer.exceeded.some(({ metric }) => metric === limit.metric)
  );
}

function encloses(outer: FunctionMetrics, inner: FunctionMetrics): boolean {
  const startsBefore =
    outer.startLine < inner.startLine ||
    (outer.startLine === inner.startLine && outer.startColumn <= inner.startColumn);
  const endsAfter =
    outer.endLine > inner.endLine || (outer.endLine === inner.endLine && outer.endColumn >= inner.endColumn);
  return startsBefore && endsAfter;
}

function toFunctionViolation(file: string, fn: FunctionMetrics, exceeded: ExceededLimit[]): CodeViolation {
  const { startLine, endLine } = fn;
  const exceedsCognitiveComplexity = exceeded.some(({ metric }) => metric === cognitiveComplexityMetric);
  return {
    ...toViolation({ file, startLine, endLine }, 'function', exceeded),
    name: qualifyFunctionName(fn),
    ...(exceedsCognitiveComplexity && fn.cognitiveBlocks.length > 0 && { largestBlocks: fn.cognitiveBlocks }),
  };
}

/** How the text reports show the configuration that yields a value, empty without one. */
export function describeConfiguration(configuration: readonly DirectiveCondition[] = []): string {
  const conditions = configuration.map(({ line, satisfied }) => `L${line} ${satisfied ? 'true' : 'false'}`);
  return conditions.length > 0 ? `maximal with directive conditions ${conditions.join(', ')}` : '';
}

/** How reports name a function: with the type or module it is a member of, so that it can be found. */
export function qualifyFunctionName({ name = '<anonymous>', containerName }: FunctionMetrics): string {
  return containerName ? `${containerName}.${name}` : name;
}

function toViolation(location: BlockLocation, kind: CodeViolation['kind'], exceeded: ExceededLimit[]): CodeViolation {
  const level = exceeded.some((limit) => limit.level === 'error') ? 'error' : 'warning';
  return { kind, level, ...location, exceeded };
}

function collectExceeded<Subject>(
  thresholds: readonly Threshold<Subject>[],
  subject: Subject,
  limits: LimitsByLevel
): ExceededLimit[] {
  return thresholds.flatMap((threshold) => findExceeded(threshold, subject, limits, (value, limit) => value > limit));
}

/** The most severe violated limit of the threshold, if any. */
function findExceeded<Subject>(
  threshold: Threshold<Subject>,
  subject: Subject,
  limits: LimitsByLevel,
  violates: (value: number, limit: number) => boolean
): ExceededLimit[] {
  const value = threshold.measure(subject);
  const level = levels.findLast((candidate) => violates(value, limits[candidate][threshold.metric] as number));
  const configuration = threshold.configuration?.(subject);
  return level
    ? [
        {
          metric: threshold.metric,
          label: threshold.label,
          value,
          level,
          limit: limits[level][threshold.metric] as number,
          ...(configuration && { configuration }),
        },
      ]
    : [];
}

function isEndedByIndentation(metrics: CodeMetrics): boolean {
  return metrics.language === 'python';
}

/**
 * Whether the hunk changes the head lines [startLine, endLine]. A hunk without head lines (a pure
 * deletion) sits between its headStart line and the next one. Where indentation ends a span, its
 * last line is a statement rather than a closing delimiter, so a deletion right after that line may
 * have removed the span's tail; `endsByIndentation` counts it as touching, since the head alone
 * cannot tell it from a deletion after the span.
 */
function touchesSpan(hunk: LineHunk, startLine: number, endLine: number, endsByIndentation = false): boolean {
  return hunk.headCount === 0
    ? hunk.headStart >= startLine && (hunk.headStart < endLine || (endsByIndentation && hunk.headStart === endLine))
    : hunk.headStart <= endLine && hunk.headStart + hunk.headCount > startLine;
}

/** The cross-file groups with an occurrence in each of the given files. */
function indexGroupsByFile(
  crossFileDuplication: CrossFileDuplicationMetrics | undefined,
  files: ReadonlySet<string>
): Map<string, CrossFileDuplicateBlockGroup[]> {
  const groupsByFile = new Map<string, CrossFileDuplicateBlockGroup[]>();
  for (const group of crossFileDuplication?.groups ?? []) {
    for (const file of group.files) {
      if (files.has(file)) {
        const groups = groupsByFile.get(file) ?? [];
        groups.push(group);
        groupsByFile.set(file, groups);
      }
    }
  }
  return groupsByFile;
}

/**
 * One violation per duplicated region of the file: its clone occurrences, within-file and
 * cross-file, that hold at least the duplicated lines of a level (with `hunks`, only those
 * overlapping added lines), with overlapping occurrences merged into one region unless they are
 * copies of each other.
 */
function collectDuplicationViolations(
  { file, metrics, hunks }: CheckedFile,
  crossFileGroups: readonly CrossFileDuplicateBlockGroup[],
  limits: LimitsByLevel,
  { minSimilarityPercent }: CheckedDuplication,
  allow: Allow
): CodeViolation[] {
  const findExceededLines = (duplicatedLineCount: number): ExceededLimit[] =>
    findExceeded(duplicationThreshold, { duplicatedLineCount }, limits, (value, limit) => value >= limit);
  const groups: CloneOccurrence[][] = [
    ...metrics.duplication.duplicateBlockGroups.map((group) => group.map((occurrence) => ({ ...occurrence, file }))),
    ...crossFileGroups.map((group) => group.occurrences.map((occurrence) => toCloneOccurrence(occurrence))),
  ];
  const isReported = (block: CloneOccurrence): boolean =>
    block.file === file &&
    findExceededLines(block.lineNumbers.length).length > 0 &&
    (!hunks || hunks.some((hunk) => hunk.headCount > 0 && touchesSpan(hunk, block.startLine, block.endLine)));
  const groupOf = new Map(groups.flatMap((group) => group.map((occurrence) => [occurrence, group] as const)));
  // Copies of one group that share a line (the branches of an `else if` chain, the entries of a
  // list) stay apart: merged, they would be one block without a copy. One lying within another is
  // a repetition inside that block, not a block beside it.
  const areCopies = (left: CloneOccurrence, right: CloneOccurrence): boolean =>
    groupOf.get(left) === groupOf.get(right) && !contains(left, right) && !contains(right, left);
  const reportedBlocks = groups.flat().filter((occurrence) => isReported(occurrence));
  return mergeOverlapping(reportedBlocks, areCopies).flatMap(({ merged, sources }) => {
    // Occurrences that overlap share lines, which count once.
    const exceeded = allow(
      findExceededLines(new Set(sources.flatMap((source) => source.lineNumbers)).size),
      ({ target }) => !target || (target.startLine <= merged.startLine && merged.startLine <= target.endLine)
    );
    if (exceeded.length === 0) {
      return [];
    }
    const listCopies = (minTokenPercent: number): BlockLocation[] =>
      mergeOverlapping(
        sources.flatMap((source) => {
          // The region merges every clone that overlaps it, so a copy of an occurrence lying
          // within a larger one is measured against the larger one.
          const tokenCount = Math.max(
            ...sources.filter((outer) => contains(outer, source)).map((outer) => outer.tokenCount)
          );
          return (groupOf.get(source) ?? []).filter(
            (copy) =>
              copy.tokenCount * 100 >= tokenCount * minTokenPercent &&
              // The region's own occurrences are among the copies of the groups it belongs to, and
              // so may be an occurrence within one of them that is not reported itself: a
              // repetition inside the block, not another place.
              !sources.some((outer) => contains(outer, copy))
          );
        }),
        areCopies
      )
        // The largest say the most about what to share.
        .toSorted((left, right) => sumTokens(right.sources) - sumTokens(left.sources))
        .map((partner) => partner.merged);
    // A group joins a block with every place repeating a part of it: a function another file
    // copies whole is grouped with each file holding a few of its lines. Such a fragment is not a
    // copy of the block: sharing it would not remove the block, and a report listing it reads as
    // one more copy. Sizes are compared in tokens, since the same code may be laid out over any
    // number of lines.
    const copies = listCopies(minSimilarityPercent);
    return {
      ...toViolation(merged, 'duplication', exceeded),
      // A block whose parts were matched with different places has no copy of its size. The
      // places then are all that locates what it repeats.
      partners: copies.length > 0 ? copies : listCopies(0),
    };
  });
}

function toCloneOccurrence(occurrence: CrossFileDuplicateOccurrence): CloneOccurrence {
  const { lineNumbers } = occurrence;
  assert.ok(lineNumbers, `No matched lines for ${occurrence.file}, a scanned file.`);
  return { ...occurrence, lineNumbers };
}

function sumTokens(occurrences: readonly CloneOccurrence[]): number {
  return occurrences.reduce((sum, occurrence) => sum + occurrence.tokenCount, 0);
}

/**
 * The locations with those overlapping in the same file merged, except those `areCopies` holds
 * for, ordered by file, then line.
 */
function mergeOverlapping(
  locations: readonly CloneOccurrence[],
  areCopies: (left: CloneOccurrence, right: CloneOccurrence) => boolean
): { merged: BlockLocation; sources: CloneOccurrence[] }[] {
  const regions: { merged: BlockLocation; sources: CloneOccurrence[] }[] = [];
  const ordered = locations.toSorted(
    (left, right) => compareStrings(left.file, right.file) || left.startLine - right.startLine
  );
  for (const location of ordered) {
    const last = regions.at(-1);
    // A block containing the location holds it whatever it is a copy of.
    const joins =
      last &&
      overlaps(last.merged, location) &&
      (last.sources.some((source) => contains(source, location)) ||
        !last.sources.some((source) => areCopies(source, location)));
    if (joins) {
      last.merged.endLine = Math.max(last.merged.endLine, location.endLine);
      last.sources.push(location);
    } else {
      const { file, startLine, endLine } = location;
      regions.push({ merged: { file, startLine, endLine }, sources: [location] });
    }
  }
  return regions;
}

/** Whether `outer` spans every line of `inner`; a block contains itself. */
function contains(outer: BlockLocation, inner: BlockLocation): boolean {
  return outer.file === inner.file && outer.startLine <= inner.startLine && inner.endLine <= outer.endLine;
}

function overlaps(left: BlockLocation, right: BlockLocation): boolean {
  return left.file === right.file && left.startLine <= right.endLine && right.startLine <= left.endLine;
}

/** Code-unit order, so reports do not depend on the locale. */
export function compareStrings(left: string, right: string): number {
  return left < right ? -1 : left > right ? 1 : 0;
}
