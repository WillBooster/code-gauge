import assert from 'node:assert/strict';

import type { CrossFileDuplicateBlockGroup, CrossFileDuplicateOccurrence } from './crossFileDuplication.js';
import { collectDuplicatedLineNumbers, formatPath, type ScanResult } from './scan.js';
import { type BlockLocation, compareStrings, qualifyFunctionName } from './thresholdCheck.js';
import type { DuplicateBlockOccurrence, FunctionMetrics } from './types.js';

interface RankedGroup {
  redundantLines: number;
  occurrences: (BlockLocation & { matchedLines: number; functionName?: string })[];
}

export function rankDuplicates(
  result: ScanResult,
  top: number
): { ranked: RankedGroup[]; duplicatedLineCount: number } {
  let duplicatedLineCount = 0;
  const functions = new Map<string, FunctionMetrics[]>();
  const crossFile = result.crossFileDuplication?.groups ?? [];
  const groups = crossFile.map(({ occurrences }) => scoreGroup(occurrences));
  const repeated = repeatedCopiesByFile(crossFile);
  for (const { file, metrics } of result.files) {
    const relative = formatPath(file, result.displayRoot);
    functions.set(relative, metrics.functions);
    duplicatedLineCount += collectDuplicatedLineNumbers(metrics, result.crossFileDuplication, relative).size;
    for (const group of metrics.duplication.duplicateBlockGroups) {
      if (repeated.get(relative)?.some((copies) => coversGroup(copies, group))) continue;
      groups.push(scoreGroup(group.map((copy) => ({ ...copy, file: relative }))));
    }
  }
  const ranked = groups
    .filter(({ redundantLines }) => redundantLines > 0)
    .toSorted((a, b) => b.redundantLines - a.redundantLines);
  for (const group of ranked.slice(0, top)) {
    for (const copy of group.occurrences) {
      copy.functionName = enclosingName(functions.get(copy.file) ?? [], copy);
    }
  }
  return { ranked, duplicatedLineCount };
}

function repeatedCopiesByFile(groups: CrossFileDuplicateBlockGroup[]): Map<string, CrossFileDuplicateOccurrence[][]> {
  const repeated = new Map<string, CrossFileDuplicateOccurrence[][]>();
  for (const { occurrences } of groups) {
    for (const [file, copies] of Map.groupBy(occurrences, (copy) => copy.file)) {
      if (copies.length < 2) continue;
      const candidates = repeated.get(file) ?? [];
      candidates.push(copies);
      repeated.set(file, candidates);
    }
  }
  return repeated;
}

function coversGroup(copies: CrossFileDuplicateOccurrence[], group: DuplicateBlockOccurrence[]): boolean {
  if (copies.length < group.length) return false;
  const remaining = new Set(copies);
  return group.every((local) => {
    for (const copy of remaining) {
      if (!coversCopy(copy, local)) continue;
      remaining.delete(copy);
      return true;
    }
    return false;
  });
}

function coversCopy(copy: CrossFileDuplicateOccurrence, local: DuplicateBlockOccurrence): boolean {
  if (copy.startLine === local.startLine && copy.endLine === local.endLine) return true;
  if (copy.startLine > local.endLine || copy.endLine < local.startLine) return false;
  const lines = new Set(copy.lineNumbers);
  const shared = local.lineNumbers.filter((line) => lines.has(line)).length;
  return shared > local.lineNumbers.length / 2 && local.lineNumbers.length - shared <= 2;
}

function scoreGroup(copies: CrossFileDuplicateOccurrence[]): RankedGroup {
  const covered = new Map<string, Set<number>>();
  let largest = 0;
  const occurrences = copies.map(({ file, startLine, endLine, lineNumbers }) => {
    assert.ok(lineNumbers, `No matched lines for ${file}, a scanned file.`);
    const lines = covered.get(file) ?? new Set<number>();
    for (const line of lineNumbers) lines.add(line);
    covered.set(file, lines);
    largest = Math.max(largest, lineNumbers.length);
    return { file, startLine, endLine, matchedLines: lineNumbers.length };
  });
  const total = [...covered.values()].reduce((sum, lines) => sum + lines.size, 0);
  occurrences.sort((a, b) => compareStrings(a.file, b.file) || a.startLine - b.startLine || a.endLine - b.endLine);
  return { redundantLines: total - largest, occurrences };
}

function enclosingName(functions: FunctionMetrics[], copy: BlockLocation): string | undefined {
  let enclosing: FunctionMetrics | undefined;
  for (const fn of functions) {
    if (!fn.name || fn.startLine > copy.startLine || fn.endLine < copy.endLine) continue;
    if (!enclosing || fn.endLine - fn.startLine < enclosing.endLine - enclosing.startLine) enclosing = fn;
  }
  return enclosing && qualifyFunctionName(enclosing);
}

export function formatDuplicateGroup({ redundantLines, occurrences }: RankedGroup): string {
  const locations = occurrences
    .slice(0, 5)
    .map(
      ({ file, startLine, endLine, functionName }) =>
        `${file}:${startLine}-${endLine}${functionName ? ` (${functionName})` : ''}`
    );
  if (locations.length < occurrences.length) locations.push('...');
  return `${redundantLines} redundant lines in ${occurrences.length} copies: ${locations.join(', ')}`;
}
