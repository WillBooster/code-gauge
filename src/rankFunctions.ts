import { readFile } from 'node:fs/promises';

import { type AllowDirective, parseAllowDirectives } from './allowDirectives.js';
import { type FileMetrics, formatPath, type ScanResult } from './scan.js';
import { qualifyFunctionName } from './thresholdCheck.js';
import type { FunctionMetrics } from './types.js';

interface Candidate {
  source: FileMetrics;
  fn: FunctionMetrics;
}

type Measures = Pick<FunctionMetrics, 'startLine' | 'endLine' | 'cognitiveComplexity' | 'ncss' | 'nestingDepth'> & {
  name: string;
  decisionPoints: number;
};
interface RankedFunction extends Measures {
  file: string;
  largestBlocks: FunctionMetrics['cognitiveBlocks'];
  allowances: Omit<AllowDirective, 'target'>[];
}

export function functionMeasures(fn: FunctionMetrics): Measures {
  return { ...functionSummary(fn), decisionPoints: fn.cyclomaticComplexity - 1 };
}

export function functionSummary(fn: FunctionMetrics): Omit<Measures, 'decisionPoints'> {
  return {
    name: qualifyFunctionName(fn),
    startLine: fn.startLine,
    endLine: fn.endLine,
    cognitiveComplexity: fn.cognitiveComplexity,
    ncss: fn.ncss,
    nestingDepth: fn.nestingDepth,
  };
}

export async function rankFunctions(
  result: ScanResult,
  top: number
): Promise<{ ranked: RankedFunction[]; total: number }> {
  const candidates = result.files.flatMap((source) => source.metrics.functions.map((fn) => ({ source, fn })));
  const ranked = interleave(candidates);
  const directives = new Map<FileMetrics, AllowDirective[]>();
  const functions = [];
  for (const { source, fn } of ranked.slice(0, top)) {
    const allowed =
      directives.get(source) ?? parseAllowDirectives(await readFile(source.file, 'utf8'), source.metrics).directives;
    directives.set(source, allowed);
    functions.push({
      file: formatPath(source.file, result.displayRoot),
      ...functionMeasures(fn),
      largestBlocks: fn.cognitiveBlocks,
      allowances: allowed
        .filter(({ target, metric }) => target === fn || (!target && metric.startsWith('function')))
        .map(({ line, metric, reason }) => ({ line, metric, reason })),
    });
  }
  return { ranked: functions, total: ranked.length };
}

function interleave(candidates: Candidate[]): Candidate[] {
  const by = (key: 'cognitiveComplexity' | 'cyclomaticComplexity'): Candidate[] =>
    candidates.toSorted((a, b) => b.fn[key] - a.fn[key] || b.fn.ncss - a.fn.ncss);
  const rankings = [by('cognitiveComplexity').values(), by('cyclomaticComplexity').values()];
  const ranked = new Set<Candidate>();
  while (ranked.size < candidates.length) {
    for (const ranking of rankings) {
      for (const candidate of ranking) {
        if (ranked.has(candidate)) continue;
        ranked.add(candidate);
        break;
      }
    }
  }
  return [...ranked];
}

export function formatRankedFunction(fn: RankedFunction): string {
  const blocks = fn.largestBlocks.map((b) => `L${b.startLine}-${b.endLine} +${b.cognitiveComplexity}`);
  const reasons = fn.allowances.map((d) => `\n   L${d.line} allows ${d.metric}: ${d.reason}`);
  return `${fn.file}:${fn.startLine}-${fn.endLine} ${fn.name}: cognitive ${fn.cognitiveComplexity}, decision points ${fn.decisionPoints}, NCSS ${fn.ncss}, nesting ${fn.nestingDepth}${blocks.length > 0 ? '; largest parts ' + blocks.join(', ') : ''}${reasons.join('')}`;
}
