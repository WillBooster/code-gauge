import { realpath } from 'node:fs/promises';
import path from 'node:path';

import { type CliOptions, loadConfig, type ResolvedOptions, resolveOptions } from './cliConfig.js';
import { type Exclusion, loadRepositoryExclusion } from './exclusion.js';
import {
  listChangedFiles,
  listRegularFilesAt,
  listRepositoryFiles,
  readFileAt,
  resolveMergeBase,
  resolveRepoRoot,
} from './git.js';
import { functionMeasures } from './rankFunctions.js';
import {
  addCrossFileDuplication,
  collectDuplicatedLineNumbers,
  configSearchDirectory,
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
interface Comparison {
  before: Totals;
  after: Totals;
  delta: Record<string, number>;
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
  const directory = await configSearchDirectory(resolved);
  const root = await realpath(await resolveRepoRoot(directory));
  const absolute = await realpath(resolved).catch(async () =>
    path.join(await realpath(directory), path.basename(resolved))
  );
  if (!isWithinDirectory(absolute, root)) throw new Error('Target outside repository.');
  const prefix = absolute === root ? '' : formatPath(absolute, root);
  const options = resolveOptions({ ...cli, includeTests: true }, await loadConfig(cli.config, directory));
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

async function snapshots(
  root: string,
  prefix: string,
  base: string,
  options: ResolvedOptions
): Promise<{ scope: Scope; before: FileMetrics[]; after: FileMetrics[] }> {
  const mergeBase = await resolveMergeBase(root, base);
  const listed = await listRepositoryFiles(root);
  if (listed.sparse || listed.warnings.length > 0)
    throw new Error(listed.warnings.join('\n') || 'Cannot compare a sparse checkout.');
  const inScope = (file: string): boolean => !prefix || file === prefix || file.startsWith(prefix + '/');
  const tree = await listRegularFilesAt(root, mergeBase);
  const original = tree.filter(inScope);
  const current = [...listed.files].filter(inScope);
  if (prefix && current.length === 0 && original.length === 0)
    throw new Error(`No Git-visible path at ${prefix} in either revision.`);
  const exclusion = await loadRepositoryExclusion(root, new Set([...original, ...current]), options.exclude);
  const changes = await listChangedFiles(root, mergeBase);
  const renames = new Map(
    changes.flatMap((c) => (c.status === 'renamed' && c.basePath ? [[c.basePath, c.headPath] as const] : []))
  );
  const scope = { root, mergeBase, options, exclusion, renames };
  const result = await scanListedFiles(
    root,
    current,
    { ...options, loadExclusion: async () => exclusion },
    new Set(),
    prefix
  );
  const errors = [...result.errors, ...result.warnings];
  if (errors.length > 0 || result.fatalError) throw new Error(result.fatalError ?? errors.join('\n'));
  const before = await baseFiles(scope, prefix, original, result.files, new Set(changes.map((c) => c.basePath)));
  return { scope, before, after: result.files };
}

async function baseFiles(
  scope: Scope,
  prefix: string,
  original: string[],
  current: FileMetrics[],
  changed: ReadonlySet<string | undefined>
): Promise<FileMetrics[]> {
  const unchanged = new Map(current.map((f) => [formatPath(f.file, scope.root), f]));
  const before: FileMetrics[] = [];
  for (const name of original) {
    const measured = changed.has(name) ? await measureOriginal(scope, prefix, name) : unchanged.get(name);
    if (measured) before.push(measured);
  }
  return before;
}

async function measureOriginal(
  { root, mergeBase, options, exclusion }: Scope,
  prefix: string,
  name: string
): Promise<FileMetrics | undefined> {
  const file = path.join(root, name);
  const relative = prefix && name !== prefix ? name.slice(prefix.length + 1) : name;
  const language = getLanguage(name, options);
  if (!language || !isScannedPath(relative, options) || exclusion.isExcludedPath(file)) return;
  const code = await readFileAt(root, mergeBase, name);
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
  const before = totals(scope, oldFiles);
  const after = totals(scope, newFiles);
  const delta = Object.fromEntries(
    Object.entries(after).map(([key, value]) => [key, value - before[key as keyof typeof before]])
  );
  const changes = changedFunctions(scope, oldFiles, newFiles);
  return { before, after, delta, totalChangedFunctions: changes.length, changes: changes.slice(0, scope.options.top) };
}

function totals({ root, options }: Scope, files: FileMetrics[]): Totals {
  const scan: ScanResult = { files, displayRoot: root, errors: [], warnings: [], generatedFiles: [] };
  addCrossFileDuplication(scan, options);
  let decisionPoints = 0;
  let duplicatedLineCount = 0;
  for (const { metrics, file } of files) {
    for (const fn of metrics.functions) decisionPoints += fn.cyclomaticComplexity - 1;
    duplicatedLineCount += collectDuplicatedLineNumbers(
      metrics,
      scan.crossFileDuplication,
      formatPath(file, root)
    ).size;
  }
  return { ...summarize(files), decisionPoints, duplicatedLineCount };
}

function changedFunctions(scope: Scope, oldFiles: FileMetrics[], newFiles: FileMetrics[]): Change[] {
  const before = indexFunctions(oldFiles, scope.root, scope.renames);
  const after = indexFunctions(newFiles, scope.root);
  const changes = [];
  for (const key of new Set([...before.keys(), ...after.keys()])) {
    const old = before.get(key) ?? [];
    const current = after.get(key) ?? [];
    if (old.length > 1 || current.length > 1) continue;
    const [left] = old;
    const [right] = current;
    const delta = {
      ncss: (right?.ncss ?? 0) - (left?.ncss ?? 0),
      decisionPoints: (right?.decisionPoints ?? 0) - (left?.decisionPoints ?? 0),
      cognitiveComplexity: (right?.cognitiveComplexity ?? 0) - (left?.cognitiveComplexity ?? 0),
    };
    if (Object.values(delta).some((d) => d !== 0) || !left || !right)
      changes.push({ before: left, after: right, delta });
  }
  return changes.toSorted(
    (a, b) =>
      Math.abs(b.delta.ncss) - Math.abs(a.delta.ncss) ||
      Math.abs(b.delta.decisionPoints) - Math.abs(a.delta.decisionPoints)
  );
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
