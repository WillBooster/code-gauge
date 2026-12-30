#!/usr/bin/env node

import { defineCommand, type Options, runCli } from '@willbooster/args';
import { getErrorMessage, parsePositiveInteger } from '@willbooster/shared-lib';

import { runCheckCommand } from './checkCommand.js';
import { type CliOptions, configFileName, loadConfig, type ResolvedOptions, resolveOptions } from './cliConfig.js';
import type { CrossFileDuplicationMetrics } from './crossFileDuplication.js';
import { runDiffCommand } from './diffCommand.js';
import { loadExclusion } from './exclusion.js';
import { formatDuplicateGroup, rankDuplicates } from './rankDuplicates.js';
import { formatRankedFunction, functionSummary, rankFunctions } from './rankFunctions.js';
import {
  addCrossFileDuplication,
  collectDuplicatedLineNumbers,
  configSearchDirectory,
  formatPath,
  resolveTarget,
  type ScanResult,
  scanTarget,
  summarize,
  writeStderr,
  writeStdout,
} from './scan.js';
import { type Level, thresholds } from './thresholds.js';
import type { FunctionMetrics } from './types.js';

type WorstFunction = ReturnType<typeof functionSummary>;

/**
 * One ranked refactoring candidate. The score is the sum of the file's repo-relative percentile
 * ranks (each in [0, 1)) over three dimensions: worst-function cognitive complexity, duplicated
 * lines (within-file and cross-file combined), and file NCSS. Ranking is relative to the scanned
 * project, so no absolute threshold is involved.
 */
interface RankedFile {
  file: string;
  score: number;
  worstFunction?: WorstFunction;
  /** Distinct lines covered by within-file duplicate blocks or cross-file duplicate occurrences. */
  duplicatedLineCount: number;
  /** duplicatedLineCount / code lines (0 when the file has no code). */
  duplicatedLineRatio: number;
  /** Other files sharing cross-file duplicate blocks; filled only for the reported top files. */
  crossFilePartners: string[];
  ncss: number;
  codeLines: number;
}

/** Caps how many cross-file partners a ranked file lists so the report stays scannable. */
const maxCrossFilePartners = 3;

const sharedOptions = {
  config: {
    type: 'string',
    placeholder: 'path',
    description: `config file to use instead of the auto-detected ${configFileName}`,
  },
  duplicationMinTokens: {
    type: 'string',
    placeholder: 'number',
    description: 'minimum normalized token count for a duplicate region (default 40)',
    parse: parsePositiveIntegerOption,
  },
  duplicationMaxGapTokens: {
    type: 'string',
    placeholder: 'number',
    description: 'maximum token gap merged into one gapped clone group; 0 disables merging (default 30)',
    parse: parseNonNegativeInteger,
  },
  duplicationMinSimilarityPercent: {
    type: 'string',
    placeholder: 'number',
    description:
      'minimum similarity percent (1-100) for near-miss (Type-3) clone blocks; 100 reports exact matches only (default 70)',
    parse: parsePercentInteger,
  },
  json: { type: 'boolean', description: 'print JSON output' },
} as const satisfies Options;

const includeTestsOption = {
  includeTests: { type: 'boolean', description: 'include test files and test directories' },
} as const satisfies Options;

const rank = defineCommand({
  name: 'rank',
  description: 'Rank files, functions or duplicate groups by refactoring priority',
  options: {
    ...sharedOptions,
    ...includeTestsOption,
    duplicates: { type: 'boolean', description: 'rank duplicate groups by redundant lines' },
    functions: {
      type: 'boolean',
      description: 'alternate functions by cognitive complexity and decision points',
      conflicts: ['duplicates'],
    },
    top: {
      type: 'string',
      placeholder: 'number',
      description: 'maximum candidates to report (default: 10)',
      parse: parsePositiveIntegerOption,
    },
    failOnError: { type: 'boolean', description: 'exit with code 1 when files or directories cannot be scanned' },
  },
  positionals: { target: { type: 'string', default: '.', description: 'file or directory to measure' } },
  run: ({ target, ...options }) => runRankCommand(target, options),
});

const diff = defineCommand({
  name: 'diff',
  description: 'Compare production and test metrics at the merge base and in the working tree',
  options: {
    ...sharedOptions,
    base: {
      type: 'string',
      required: true,
      placeholder: 'ref',
      description: 'compare with the merge base of this ref and HEAD',
    },
    top: {
      type: 'string',
      placeholder: 'number',
      description: 'maximum entries per file or function list (default: 10)',
      parse: parsePositiveIntegerOption,
    },
  },
  positionals: {
    target: {
      type: 'string',
      default: '.',
      description: 'path in the current checkout under an existing directory',
    },
  },
  run: ({ target, ...options }) => runDiffCommand(target, options),
});

const metricNames = thresholds.map(({ metric }) => metric).join(', ');

const check = defineCommand({
  name: 'check',
  description:
    'Report every exceeded threshold as a warning or an error (exit 1 on errors, 2 when files cannot be measured); with --base, only in what the change touches',
  options: {
    ...sharedOptions,
    ...includeTestsOption,
    base: {
      type: 'string',
      placeholder: 'ref',
      description:
        'report code violations only in what the working tree changed since the merge-base of this git ref and HEAD; the share of test code still covers every file',
    },
    warn: {
      type: 'string',
      multiple: true,
      placeholder: 'metric=limit',
      description: `the warning limit of a metric: a non-negative number, or "off" to disable it; metrics: ${metricNames}`,
      parse: (value) => parseRuleSetting(value, 'warning'),
    },
    error: {
      type: 'string',
      multiple: true,
      placeholder: 'metric=limit',
      description: `the error limit of a metric: a non-negative number, or "off" to disable it; metrics: ${metricNames}`,
      parse: (value) => parseRuleSetting(value, 'error'),
    },
  },
  positionals: { target: { type: 'string', default: '.', description: 'file or directory to check' } },
  async run({ target, warn = [], error = [], ...options }) {
    const rules: Record<string, Partial<Record<Level, number>>> = {};
    for (const { metric, level, limit } of [...warn, ...error]) {
      rules[metric] = { ...rules[metric], [level]: limit };
    }
    await runCheckCommand(target, options, rules);
  },
  onUsageError(error) {
    // Exit code 1 means error-level violations, so a rejected command line must not use it.
    error.exitCode = 2;
    if (/--(?:warning|error)-(?:max|min)-/u.test(error.message)) {
      error.footer =
        'Per-threshold options were replaced: use --warn <metric=limit> or --error <metric=limit>, e.g. --error functionNcss=80.';
    }
  },
});

// oxlint-disable-next-line unicorn/prefer-top-level-await -- CommonJS build output cannot preserve top-level await.
void runCli(
  defineCommand({
    name: 'code-gauge',
    description: 'Rank refactoring candidates, compare revisions or check thresholds.',
    commands: [rank, diff, check],
    defaultCommand: 'rank',
  })
).catch((error: unknown) => {
  writeStderr(`Error: ${getErrorMessage(error)}\n`);
  process.exitCode = 1;
});

async function runRankCommand(
  target: string,
  cliOptions: CliOptions & { duplicates?: boolean; functions?: boolean }
): Promise<void> {
  const resolvedTarget = resolveTarget(target);
  const searchDirectory = await configSearchDirectory(resolvedTarget);
  const config = await loadConfig(cliOptions.config, searchDirectory);
  const options = resolveOptions(cliOptions, config);
  const result = await scanTarget(resolvedTarget, {
    ...options,
    collect: cliOptions.functions ? 'functions' : 'duplicates',
    loadExclusion: (absolutePaths) => loadExclusion(searchDirectory, options.exclude, absolutePaths),
  });
  if (!cliOptions.functions) addCrossFileDuplication(result, options);
  if (cliOptions.functions) {
    printRanking(resolvedTarget, result, options, {
      ...rankFunctions(result, options.top),
      format: formatRankedFunction,
      kind: 'Functions',
    });
  } else if (cliOptions.duplicates) {
    printRanking(resolvedTarget, result, options, {
      ...rankDuplicates(result, options.top),
      format: formatDuplicateGroup,
      kind: 'Duplicate groups',
    });
  } else {
    printRanking(resolvedTarget, result, options, {
      ranked: rankFiles(result, options.top),
      format: formatRankedFile,
      kind: 'Refactoring candidates',
    });
  }

  if (result.fatalError || (options.failOnError && result.errors.length > 0)) {
    process.exitCode = 1;
  }
}

function rankFiles(result: ScanResult, top: number): RankedFile[] {
  const candidates = result.files.map(({ file, metrics }) => {
    const formattedFile = formatPath(file, result.displayRoot);
    const duplicatedLines = collectDuplicatedLineNumbers(metrics, result.crossFileDuplication, formattedFile);
    return {
      file: formattedFile,
      worstFunction: findWorstFunction(metrics.functions),
      duplicatedLineCount: duplicatedLines.size,
      duplicatedLineRatio: metrics.lines.code === 0 ? 0 : duplicatedLines.size / metrics.lines.code,
      crossFilePartners: [] as string[],
      ncss: metrics.ncssCount,
      codeLines: metrics.lines.code,
    };
  });

  const cognitivePercentile = makePercentile(candidates.map((c) => c.worstFunction?.cognitiveComplexity ?? 0));
  const duplicationPercentile = makePercentile(candidates.map((c) => c.duplicatedLineCount));
  const ncssPercentile = makePercentile(candidates.map((c) => c.ncss));

  const ranked = candidates
    .map((candidate) => ({
      ...candidate,
      score:
        cognitivePercentile(candidate.worstFunction?.cognitiveComplexity ?? 0) +
        duplicationPercentile(candidate.duplicatedLineCount) +
        ncssPercentile(candidate.ncss),
    }))
    .toSorted(
      (left, right) => right.score - left.score || right.ncss - left.ncss || left.file.localeCompare(right.file)
    );
  // Partner evidence is attached only to the files that will be reported: expanding partners for
  // every scanned file first would retain TH(F^2) strings when one clone group spans F files, and
  // rescanning all groups per file would be O(files x groups) on the post-scan ranking step.
  attachCrossFilePartners(ranked.slice(0, top), result.crossFileDuplication);
  return ranked;
}

/** One pass over the groups fills the reported files' partner lists (other files sharing a group). */
function attachCrossFilePartners(
  reportedFiles: RankedFile[],
  crossFileDuplication: CrossFileDuplicationMetrics | undefined
): void {
  if (!crossFileDuplication) {
    return;
  }
  const partnersByFile = new Map(reportedFiles.map((ranked) => [ranked.file, new Set<string>()]));
  for (const group of crossFileDuplication.groups) {
    for (const file of group.files) {
      const partners = partnersByFile.get(file);
      if (!partners) {
        continue;
      }
      for (const partner of group.files) {
        if (partner !== file) {
          partners.add(partner);
        }
      }
    }
  }
  for (const ranked of reportedFiles) {
    ranked.crossFilePartners = [...(partnersByFile.get(ranked.file) ?? [])].toSorted();
  }
}

/**
 * Percentile rank within the scanned project: the fraction of files with a strictly smaller
 * value, in [0, 1). Relative ranking needs no absolute threshold, which sidesteps the metric
 * calibration problem entirely — the top of the list is worth refactoring first regardless of
 * where any cutoff would sit.
 */
function makePercentile(values: number[]): (value: number) => number {
  const sorted = values.toSorted((left, right) => left - right);
  return (value: number) => {
    let low = 0;
    let high = sorted.length;
    while (low < high) {
      const middle = (low + high) >> 1;
      if ((sorted[middle] as number) < value) {
        low = middle + 1;
      } else {
        high = middle;
      }
    }
    return sorted.length === 0 ? 0 : low / sorted.length;
  };
}

/** The highest-cognitive-complexity function; NCSS breaks ties so the larger body is reported. */
function findWorstFunction(functions: FunctionMetrics[]): WorstFunction | undefined {
  let worst: FunctionMetrics | undefined;
  for (const fn of functions) {
    if (
      !worst ||
      fn.cognitiveComplexity > worst.cognitiveComplexity ||
      (fn.cognitiveComplexity === worst.cognitiveComplexity && fn.ncss > worst.ncss)
    ) {
      worst = fn;
    }
  }
  return worst && functionSummary(worst);
}

function printRanking<T>(
  target: string,
  result: ScanResult,
  options: ResolvedOptions,
  {
    duplicatedLineCount,
    ranked,
    format,
    kind,
    total = ranked.length,
  }: {
    duplicatedLineCount?: number;
    ranked: T[];
    format: (item: T) => string;
    kind: 'Functions' | 'Duplicate groups' | 'Refactoring candidates';
    total?: number;
  }
): void {
  const reported = ranked.slice(0, options.top);
  const summary = { ...summarize(result.files), duplicatedLineCount };
  const truncated = reported.length < total;
  if (options.json) {
    const ranking =
      kind === 'Functions'
        ? { totalRankedFunctions: total, truncated, functions: reported }
        : kind === 'Duplicate groups'
          ? { totalRankedGroups: total, truncated, groups: reported }
          : { totalRankedFiles: total, truncated, files: reported };
    const report = { summary, ...ranking, errors: result.errors, warnings: result.warnings };
    writeStdout(JSON.stringify(report, undefined, 2) + '\n');
    return;
  }

  if (result.fatalError) {
    writeStderr(`Error: ${result.fatalError}\n`);
    return;
  }

  writeStdout(
    `Measured ${summary.fileCount} files under ${target} (code LOC ${summary.linesOfCode}, NCSS ${summary.ncssCount}, functions ${summary.functionCount})\n`
  );

  if (duplicatedLineCount !== undefined) writeStdout(`Duplicated lines (all copies): ${duplicatedLineCount}\n`);
  if (result.files.length === 0) {
    writeStdout('No measurable files found.\n');
  } else if (ranked.length === 0) {
    writeStdout(`No ${kind.toLowerCase()} found.\n`);
  } else {
    const totalSuffix = truncated ? ` of ${total}` : '';
    writeStdout(`\n${kind} (top ${reported.length}${totalSuffix}):\n`);
    for (const [index, item] of reported.entries()) {
      writeStdout(`${index + 1}. ${format(item)}\n`);
    }
  }

  printScanDiagnostics(
    result.warnings,
    `Degraded ${result.warnings.length} files (measured, but excluded from cross-file matching)`
  );
  printScanDiagnostics(result.errors, `Skipped ${result.errors.length} files or directories`);
}

function printScanDiagnostics(messages: string[], title: string): void {
  if (messages.length === 0) return;
  writeStderr(`\n${title}:\n`);
  for (const message of messages.slice(0, 10)) writeStderr(`- ${message}\n`);
  if (messages.length > 10) writeStderr(`- ... ${messages.length - 10} more\n`);
}

function formatRankedFile(ranked: RankedFile): string {
  const reasons: string[] = [];
  if (ranked.worstFunction) {
    const fn = ranked.worstFunction;
    reasons.push(
      `worst function ${fn.name} (L${fn.startLine}-${fn.endLine}) cognitive ${fn.cognitiveComplexity}, NCSS ${fn.ncss}, nesting ${fn.nestingDepth}`
    );
  }
  if (ranked.duplicatedLineCount > 0) {
    const partnersSuffix =
      ranked.crossFilePartners.length > 0
        ? `, shared with ${ranked.crossFilePartners.slice(0, maxCrossFilePartners).join(', ')}${ranked.crossFilePartners.length > maxCrossFilePartners ? ', ...' : ''}`
        : '';
    reasons.push(
      `duplicated lines ${ranked.duplicatedLineCount} (${Math.round(ranked.duplicatedLineRatio * 100)}%${partnersSuffix})`
    );
  }
  reasons.push(`file NCSS ${ranked.ncss}`);
  return `${ranked.file} (score ${ranked.score.toFixed(2)}): ${reasons.join('; ')}`;
}

interface RuleSetting {
  metric: string;
  level: Level;
  limit: number;
}

function parseRuleSetting(value: string, level: Level): RuleSetting {
  const separator = value.indexOf('=');
  const metric = value.slice(0, Math.max(separator, 0));
  if (separator === -1 || !thresholds.some((threshold) => threshold.metric === metric)) {
    throw new Error(
      `Expected <metric>=<limit> with one of the metrics ${thresholds.map((threshold) => threshold.metric).join(', ')}.`
    );
  }
  const written = value.slice(separator + 1);
  if (written === 'off') {
    return { metric, level, limit: Infinity };
  }
  const limit = written.trim() === '' ? Number.NaN : Number(written);
  if (!Number.isFinite(limit) || limit < 0) {
    throw new Error('Expected the limit to be a non-negative number or "off".');
  }
  return { metric, level, limit };
}

function parsePercentInteger(value: string): number {
  const parsed = parsePositiveIntegerOption(value);
  if (parsed > 100) {
    throw new Error('Expected an integer between 1 and 100.');
  }
  return parsed;
}

function parseNonNegativeInteger(value: string): number {
  if (!/^\d+$/u.test(value)) {
    throw new Error('Expected a non-negative integer.');
  }

  const parsed = Number(value);
  if (!Number.isSafeInteger(parsed) || parsed < 0) {
    throw new Error('Expected a non-negative integer.');
  }
  return parsed;
}

function parsePositiveIntegerOption(value: string): number {
  const parsed = parsePositiveInteger(value);
  if (parsed === undefined) {
    throw new Error('Expected a positive integer.');
  }
  return parsed;
}
