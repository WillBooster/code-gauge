import type { CrossFileDuplicateCandidate, CrossFileDuplicationFileData } from './duplication.js';
import { createLanguageRegistry } from './languages.js';
import {
  collectCrossFileDataNative,
  collectFunctionTokenSequencesNative,
  measureCodeNative,
  measureCodeNativeAsync,
  type NativeCrossFileDataPayload,
  type NativeHalsteadCounts,
  type NativeMetricsPayload,
} from './nativeMetrics.js';
import type { CodeMetrics, HalsteadMetrics, LanguageDefinition, LanguageName, MeasureOptions } from './types.js';

/**
 * Measures code metrics for the built-in languages. Parsing and metric passes run in the bundled
 * Rust addon (tree-sitter); this class resolves language aliases, crosses the N-API boundary, and
 * derives the Halstead float metrics from the natively measured counts.
 */
export class TreeMeasurer {
  private readonly registry = createLanguageRegistry();

  getSupportedLanguages(): LanguageName[] {
    return [...new Set([...this.registry.values()].map((language) => language.name))];
  }

  measure(code: string, options: MeasureOptions): CodeMetrics {
    const language = this.resolveLanguage(options.language);
    const includeSyntaxTree = options.includeSyntaxTree ?? false;
    const payload = measureCodeNative(code, language.name, includeSyntaxTree, options.duplication);
    return assembleNativeMetrics(payload, includeSyntaxTree);
  }

  /**
   * measure on the native addon's worker threads, for measuring files in parallel; the WebAssembly
   * binding (workerd) measures on the calling thread.
   */
  async measureAsync(code: string, options: MeasureOptions): Promise<CodeMetrics> {
    const language = this.resolveLanguage(options.language);
    const includeSyntaxTree = options.includeSyntaxTree ?? false;
    const payload = await measureCodeNativeAsync(code, language.name, includeSyntaxTree, options.duplication);
    return assembleNativeMetrics(payload, includeSyntaxTree);
  }

  /** Measures a file and collects its cross-file clone-detection contribution from one parse. */
  measureWithCrossFileData(
    code: string,
    options: MeasureOptions
  ): { metrics: CodeMetrics; crossFileData: CrossFileDuplicationFileData } {
    const language = this.resolveLanguage(options.language);
    const includeSyntaxTree = options.includeSyntaxTree ?? false;
    const payload = measureCodeNative(code, language.name, includeSyntaxTree, options.duplication, true);
    return assembleMetricsWithCrossFileData(payload, includeSyntaxTree);
  }

  /** measureWithCrossFileData on the native addon's worker threads, for measuring files in parallel. */
  async measureWithCrossFileDataAsync(
    code: string,
    options: MeasureOptions
  ): Promise<{ metrics: CodeMetrics; crossFileData: CrossFileDuplicationFileData }> {
    const language = this.resolveLanguage(options.language);
    const includeSyntaxTree = options.includeSyntaxTree ?? false;
    const payload = await measureCodeNativeAsync(code, language.name, includeSyntaxTree, options.duplication, true);
    return assembleMetricsWithCrossFileData(payload, includeSyntaxTree);
  }

  /** Collects one file's duplicate candidates for cross-file clone detection. */
  collectDuplicationCandidates(code: string, options: MeasureOptions): CrossFileDuplicateCandidate[] {
    return this.collectCrossFileDuplicationFileData(code, options).candidates;
  }

  /**
   * Collects one file's duplicate candidates, normalized tokens, and statement structure for
   * cross-file clone detection with measureCrossFileDuplication.
   */
  collectCrossFileDuplicationFileData(code: string, options: MeasureOptions): CrossFileDuplicationFileData {
    const language = this.resolveLanguage(options.language);
    return toCrossFileDuplicationFileData(
      collectCrossFileDataNative(code, language.name, options.duplication?.minTokens)
    );
  }

  /**
   * Normalized token hash sequences of every function, index-parallel to the functions array of
   * measure(): identifiers are anonymized by first occurrence within the function, literals by
   * kind, and keywords/operators kept verbatim.
   */
  collectFunctionTokenSequences(code: string, options: MeasureOptions): Int32Array[] {
    const language = this.resolveLanguage(options.language);
    return collectFunctionTokenSequencesNative(code, language.name);
  }

  private resolveLanguage(name: LanguageName): LanguageDefinition {
    const language = this.registry.get(name);
    if (!language) {
      throw new Error(`Unsupported language: ${name}`);
    }
    return language;
  }
}

function assembleMetricsWithCrossFileData(
  payload: NativeMetricsPayload,
  includeSyntaxTree: boolean
): { metrics: CodeMetrics; crossFileData: CrossFileDuplicationFileData } {
  if (!payload.crossFileData) {
    throw new Error('The native addon returned no cross-file duplication data');
  }
  return {
    metrics: assembleNativeMetrics(payload, includeSyntaxTree),
    crossFileData: toCrossFileDuplicationFileData(payload.crossFileData),
  };
}

function toCrossFileDuplicationFileData(payload: NativeCrossFileDataPayload): CrossFileDuplicationFileData {
  return {
    candidates: payload.candidates,
    tokens: payload.tokens,
    containerStatements: payload.containerStatements,
    nearMissBlocks: payload.nearMissBlocks,
    // Lets cross-file line coverage count only code lines, like within-file coverage.
    codeLineNumbers: new Set(payload.codeLineNumbers),
  };
}

/**
 * Completes a native measurement into CodeMetrics. The object is rebuilt field by field (rather
 * than spread from the parsed JSON) so the result has a stable shape, including
 * explicitly-undefined optional keys.
 */
function assembleNativeMetrics(payload: NativeMetricsPayload, includeSyntaxTree: boolean): CodeMetrics {
  return {
    language: payload.language,
    bytes: payload.bytes,
    lines: payload.lines,
    codeLineNumbers: payload.codeLineNumbers,
    functions: payload.functions.map((fn) => ({
      name: fn.name,
      containerName: fn.containerName,
      nodeType: fn.nodeType,
      startLine: fn.startLine,
      startColumn: fn.startColumn,
      endLine: fn.endLine,
      endColumn: fn.endColumn,
      cyclomaticComplexity: fn.cyclomaticComplexity,
      cognitiveComplexity: fn.cognitiveComplexity,
      cognitiveBlocks: fn.cognitiveBlocks ?? [],
      ...(fn.maximizingConfigurations && { maximizingConfigurations: fn.maximizingConfigurations }),
      nestingDepth: fn.nestingDepth,
      ncss: fn.ncss,
      parameterCount: fn.parameterCount,
      halstead: deriveHalsteadMetrics(fn.halsteadCounts),
      depDegree: fn.depDegree,
    })),
    cyclomaticComplexity: payload.cyclomaticComplexity,
    cognitiveComplexity: payload.cognitiveComplexity,
    maxCognitiveComplexity: payload.maxCognitiveComplexity,
    nestingDepth: payload.nestingDepth,
    ncssCount: payload.ncssCount,
    duplication: payload.duplication,
    halstead: deriveHalsteadMetrics(payload.halsteadCounts),
    syntaxTree: includeSyntaxTree ? payload.syntaxTree : undefined,
  };
}

function deriveHalsteadMetrics(counts: NativeHalsteadCounts): HalsteadMetrics {
  const { distinctOperators, distinctOperands, totalOperators, totalOperands } = counts;
  const vocabulary = distinctOperators + distinctOperands;
  const length = totalOperators + totalOperands;
  const volume = vocabulary === 0 ? 0 : length * Math.log2(vocabulary);
  const difficulty = distinctOperands === 0 ? 0 : (distinctOperators / 2) * (totalOperands / distinctOperands);
  const effort = difficulty * volume;

  return {
    distinctOperators,
    distinctOperands,
    totalOperators,
    totalOperands,
    vocabulary,
    length,
    volume,
    difficulty,
    effort,
  };
}

export const defaultMeasurer = new TreeMeasurer();

export function measureCode(code: string, options: MeasureOptions): CodeMetrics {
  return defaultMeasurer.measure(code, options);
}

/** Standalone helper mirroring TreeMeasurer.measureAsync for the default measurer. */
export function measureCodeAsync(code: string, options: MeasureOptions): Promise<CodeMetrics> {
  return defaultMeasurer.measureAsync(code, options);
}

/** Standalone helper mirroring TreeMeasurer.measureWithCrossFileDataAsync for the default measurer. */
export function measureCodeWithCrossFileDataAsync(
  code: string,
  options: MeasureOptions
): Promise<{ metrics: CodeMetrics; crossFileData: CrossFileDuplicationFileData }> {
  return defaultMeasurer.measureWithCrossFileDataAsync(code, options);
}

/** Standalone helper mirroring measureCode for the default measurer. */
export function collectDuplicationCandidates(code: string, options: MeasureOptions): CrossFileDuplicateCandidate[] {
  return defaultMeasurer.collectDuplicationCandidates(code, options);
}

/** Standalone helper mirroring measureCode for the default measurer. */
export function collectFunctionTokenSequences(code: string, options: MeasureOptions): Int32Array[] {
  return defaultMeasurer.collectFunctionTokenSequences(code, options);
}

/** Standalone helper mirroring measureCode for the default measurer. */
export function collectCrossFileDuplicationFileData(
  code: string,
  options: MeasureOptions
): CrossFileDuplicationFileData {
  return defaultMeasurer.collectCrossFileDuplicationFileData(code, options);
}
