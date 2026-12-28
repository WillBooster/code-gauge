import { lstatSync, realpathSync } from 'node:fs';
import path from 'node:path';

import { type CliOptions, defaultTopFileCount, loadConfig, type ResolvedOptions, resolveOptions } from './cliConfig.js';
import { createExclusion, type Exclusion, keepPaths, loadRepositoryExclusion } from './exclusion.js';
import {
  listComparisonFiles,
  matchesGitBlob,
  type ReadBlob,
  resolveMergeBase,
  resolveRepoRoot,
  withBlobReader,
} from './git.js';
import { functionMeasures } from './rankFunctions.js';
import {
  addCrossFileDuplication,
  collectDuplicatedLineNumbers,
  type FileMetrics,
  formatPath,
  getLanguage,
  isScannedPath,
  isTestName,
  isWithinDirectory,
  measureWithCrossFileData,
  resolveTarget,
  scanListedFiles,
  type ScanResult,
  summarize,
  writeStdout,
} from './scan.js';

type Entry = ReturnType<typeof functionMeasures> & { file: string };
type Totals = ReturnType<typeof summarize> & { decisionPoints: number; duplicatedLineCount: number };
interface Change {
  before?: Entry;
  after?: Entry;
  delta: Pick<Entry, 'ncss' | 'decisionPoints' | 'cognitiveComplexity'>;
}
interface FileChange {
  file: string;
  delta: Totals;
}
interface Comparison {
  before: Totals;
  after: Totals;
  delta: Totals;
  totalChangedFiles: number;
  fileChanges: FileChange[];
  totalChangedFunctions: number;
  changes: Change[];
}
interface Scope {
  root: string;
  mergeBase: string;
  options: ResolvedOptions;
  exclusion: Exclusion;
  renames: Map<string, string>;
}

export async function runDiffCommand(target: string, cli: CliOptions & { base: string }): Promise<void> {
  const resolved = resolveTarget(target);
  const root = realpathSync(await resolveRepoRoot(process.cwd()));
  if (!isWithinDirectory(resolved, root)) throw new Error('Target outside the current checkout.');
  const prefix = resolved === root ? '' : formatPath(resolved, root);
  const directory = diffConfigDirectory(root, prefix);
  const config = await loadConfig(cli.config, directory, 'strict');
  if (
    cli.config &&
    config.config.exclude?.length &&
    (!isWithinDirectory(config.directory, root) ||
      !isWithinDirectory(directory, config.directory) ||
      realpathSync.native(path.dirname(cli.config)) !== realpathSync.native(config.directory))
  ) {
    throw new Error(
      `For diff, put the exclusion config in ${directory} or an ancestor up to ${root}. Use its direct Git path and make patterns relative to that directory.`
    );
  }
  const options = resolveOptions({ ...cli, top: cli.top ?? defaultTopFileCount, includeTests: true }, config);
  const { scope, before, after } = await snapshots(root, prefix, cli.base, options);
  const report = {
    base: cli.base,
    mergeBase: scope.mergeBase,
    target: prefix || '.',
    production: compare(scope, before, after, false),
    tests: compare(scope, before, after, true),
  };
  writeStdout(
    options.json
      ? JSON.stringify(report, undefined, 2) + '\n'
      : `Changes since ${scope.mergeBase} under ${report.target}\n${formatComparison('Production', report.production)}${formatComparison('Tests', report.tests)}`
  );
}

function diffConfigDirectory(root: string, prefix: string): string {
  let directory = root;
  for (const segment of prefix.split('/')) {
    const entry = path.join(directory, segment);
    if (!lstatSync(entry, { throwIfNoEntry: false })?.isDirectory()) {
      if (entry !== path.join(root, prefix))
        throw new Error(`${prefix}: target ${entry} directly to compare its contents.`);
      break;
    }
    directory = entry;
  }
  return directory;
}

async function snapshots(
  root: string,
  prefix: string,
  base: string,
  options: ResolvedOptions
): Promise<{ scope: Scope; before: FileMetrics[]; after: FileMetrics[] }> {
  const mergeBase = await resolveMergeBase(root, base);
  const { files, tree, targetIsLink, sparse, warnings, renames, hasReplacements } = await listComparisonFiles(
    root,
    prefix,
    mergeBase
  );
  if (sparse || warnings.length > 0) throw new Error(warnings.join('\n') || 'Cannot compare a sparse checkout.');
  if (targetIsLink && tree.size === 0)
    throw new Error(`${prefix}: symbolic link, specify the Git path of its destination.`);
  const explicitFiles = new Set([path.join(root, prefix)]);
  const patterns = createExclusion(options.exclude);
  const paths = [...new Set([...tree.keys(), ...files])].filter(
    (name) =>
      name !== prefix && isComparisonSource(name, prefix, options) && !patterns.isExcludedPath(path.join(root, name))
  );
  const exclusion = keepPaths(await loadRepositoryExclusion(root, paths, options.exclude, 'git'), explicitFiles);
  const scope = { root, mergeBase, options, exclusion, renames };
  const unchanged = new Set<string>();
  const result = await scanListedFiles(
    root,
    files,
    {
      ...options,
      gitSnapshot: {
        exclusion,
        onRead(file, code) {
          const name = formatPath(file, root);
          const id = tree.get(name);
          if (!hasReplacements && id && matchesGitBlob(code, id)) unchanged.add(name);
        },
      },
    },
    explicitFiles,
    prefix
  );
  const errors = [...result.errors, ...result.warnings];
  if (errors.length > 0 || result.fatalError) throw new Error(result.fatalError ?? errors.join('\n'));
  const before = await baseFiles(scope, prefix, tree, result.files, unchanged);
  if (prefix && before.length === 0 && result.files.length === 0)
    throw new Error(`${prefix}: no measurable source in either revision.`);
  return { scope, before, after: result.files };
}

function isComparisonSource(name: string, prefix: string, options: ResolvedOptions): boolean {
  const relative = prefix && name !== prefix ? name.slice(prefix.length + 1) : name;
  return isScannedPath(relative, options, name === prefix);
}

async function baseFiles(
  scope: Scope,
  prefix: string,
  tree: ReadonlyMap<string, string>,
  current: FileMetrics[],
  unchanged: ReadonlySet<string>
): Promise<FileMetrics[]> {
  const byName = new Map(current.map((f) => [formatPath(f.file, scope.root), f]));
  return await withBlobReader(scope.root, async (read) => {
    const before: FileMetrics[] = [];
    for (const [name, id] of tree) {
      const measured = unchanged.has(name) ? byName.get(name) : await measureOriginal(scope, prefix, name, id, read);
      if (measured) before.push(measured);
    }
    return before;
  });
}

async function measureOriginal(
  { root, options, exclusion }: Scope,
  prefix: string,
  name: string,
  id: string,
  read: ReadBlob
): Promise<FileMetrics | undefined> {
  const file = path.join(root, name);
  const language = getLanguage(name, options, name === prefix);
  if (!language || !isComparisonSource(name, prefix, options) || exclusion.isExcludedPath(file)) return;
  const code = await read(id);
  if (exclusion.isGeneratedCode(file, code)) return;
  const { metrics, crossFileData, crossFileError } = await measureWithCrossFileData(code, {
    language,
    duplication: options.duplication,
  });
  if (crossFileError) throw new Error(`${name}: ${crossFileError}`);
  return { file, metrics, duplicationCandidates: crossFileData };
}

function compare(scope: Scope, original: FileMetrics[], current: FileMetrics[], tests: boolean): Comparison {
  const select = (f: FileMetrics): boolean => isTestName(formatPath(f.file, scope.root)) === tests;
  const oldFiles = original.filter(select);
  const newFiles = current.filter(select);
  const after = measureGroup(scope, newFiles);
  const renames = new Map([...scope.renames].filter(([, to]) => after.byFile.has(to)));
  const before = measureGroup(scope, oldFiles, renames);
  const files = rankedChanges(before.byFile, after.byFile, (file, left, right) => ({
    file,
    delta: difference(left, right),
  }));
  const changes = changedFunctions({ ...scope, renames }, oldFiles, newFiles);
  return {
    before: before.totals,
    after: after.totals,
    delta: difference(before.totals, after.totals),
    totalChangedFiles: files.length,
    fileChanges: files.slice(0, scope.options.top),
    totalChangedFunctions: changes.length,
    changes: changes.slice(0, scope.options.top),
  };
}

function measureGroup(
  { root, options }: Scope,
  files: FileMetrics[],
  renames?: Map<string, string>
): { totals: Totals; byFile: Map<string, Totals> } {
  const scan: ScanResult = { files, displayRoot: root, errors: [], warnings: [], generatedFiles: [] };
  addCrossFileDuplication(scan, options);
  const byFile = new Map<string, Totals>();
  const totals = { ...summarize(files), decisionPoints: 0, duplicatedLineCount: 0 };
  for (const source of files) {
    const file = formatPath(source.file, root);
    const counts = {
      ...summarize([source]),
      decisionPoints: source.metrics.functions.reduce((sum, fn) => sum + fn.cyclomaticComplexity - 1, 0),
      duplicatedLineCount: collectDuplicatedLineNumbers(source.metrics, scan.crossFileDuplication, file).size,
    };
    totals.decisionPoints += counts.decisionPoints;
    totals.duplicatedLineCount += counts.duplicatedLineCount;
    byFile.set(renames?.get(file) ?? file, counts);
  }
  return { totals, byFile };
}

function rankedChanges<T, C extends Change | FileChange>(
  before: Map<string, T>,
  after: Map<string, T>,
  compareEntry: (key: string, left?: T, right?: T) => C | undefined
): C[] {
  const changes: C[] = [];
  for (const key of new Set([...before.keys(), ...after.keys()])) {
    const left = before.get(key);
    const right = after.get(key);
    const change = compareEntry(key, left, right);
    if (
      change &&
      (left === undefined || right === undefined || Object.values(change.delta).some((value) => value !== 0))
    ) {
      changes.push(change);
    }
  }
  return changes.toSorted(byImpact);
}

const emptyTotals = { ...summarize([]), decisionPoints: 0, duplicatedLineCount: 0 };

function difference(before = emptyTotals, after = emptyTotals): Totals {
  return {
    fileCount: after.fileCount - before.fileCount,
    functionCount: after.functionCount - before.functionCount,
    linesOfCode: after.linesOfCode - before.linesOfCode,
    ncssCount: after.ncssCount - before.ncssCount,
    maxCognitiveComplexity: after.maxCognitiveComplexity - before.maxCognitiveComplexity,
    decisionPoints: after.decisionPoints - before.decisionPoints,
    duplicatedLineCount: after.duplicatedLineCount - before.duplicatedLineCount,
  };
}

function changedFunctions(scope: Scope, oldFiles: FileMetrics[], newFiles: FileMetrics[]): Change[] {
  const before = indexFunctions(oldFiles, scope.root, scope.renames);
  const after = indexFunctions(newFiles, scope.root);
  return rankedChanges(before, after, (_, old = [], current = []) => {
    if (old.length > 1 || current.length > 1) return;
    const [left] = old;
    const [right] = current;
    const delta = {
      ncss: (right?.ncss ?? 0) - (left?.ncss ?? 0),
      decisionPoints: (right?.decisionPoints ?? 0) - (left?.decisionPoints ?? 0),
      cognitiveComplexity: (right?.cognitiveComplexity ?? 0) - (left?.cognitiveComplexity ?? 0),
    };
    return { before: left, after: right, delta };
  });
}

function byImpact(a: FileChange | Change, b: FileChange | Change): number {
  const ncss = ({ delta }: FileChange | Change): number => Math.abs('ncss' in delta ? delta.ncss : delta.ncssCount);
  return ncss(b) - ncss(a) || Math.abs(b.delta.decisionPoints) - Math.abs(a.delta.decisionPoints);
}

function indexFunctions(files: FileMetrics[], root: string, renames?: Map<string, string>): Map<string, Entry[]> {
  const entries = files.flatMap((source) => {
    const file = formatPath(source.file, root);
    return source.metrics.functions.filter((fn) => fn.name).map((fn) => ({ file, ...functionMeasures(fn) }));
  });
  return Map.groupBy(entries, ({ file, name }) => JSON.stringify([renames?.get(file) ?? file, name]));
}

function formatComparison(title: string, report: Comparison): string {
  const lines = [`\n${title.padEnd(25)}    Before     After     Delta`];
  for (const [metric, value] of Object.entries(report.before)) {
    const after = report.after[metric as keyof typeof report.after];
    lines.push(metric.padEnd(25) + [value, after, after - value].map((n) => String(n).padStart(10)).join(''));
  }
  if (report.fileChanges.length > 0)
    lines.push(`Files (top ${report.fileChanges.length} of ${report.totalChangedFiles}):`);
  for (const { file, delta } of report.fileChanges) {
    const changes = Object.entries(delta)
      .filter(([, value]) => value !== 0)
      .map(([metric, value]) => `${metric} ${value}`);
    lines.push(`  ${file}: ${changes.join(', ')}`);
  }
  if (report.changes.length > 0)
    lines.push(`Unique named functions (top ${report.changes.length} of ${report.totalChangedFunctions}):`);
  for (const { before, after, delta } of report.changes) {
    const entry = after ?? before!;
    const action = before ? (after ? 'changed' : 'removed') : 'added';
    lines.push(
      `  ${action} ${entry.file}:${entry.startLine} ${entry.name}: NCSS ${delta.ncss}, decisions ${delta.decisionPoints}, cognitive ${delta.cognitiveComplexity}`
    );
  }
  return lines.join('\n') + '\n';
}
