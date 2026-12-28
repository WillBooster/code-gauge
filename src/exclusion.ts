import { realpath } from 'node:fs/promises';
import path from 'node:path';

import { type LinguistAttributes, readLinguistAttributes, resolveRepoRoot } from './git.js';

/**
 * Files left out of measurement beyond the built-in directory and file-name rules: configured
 * glob patterns, files git attributes mark `linguist-generated` or `linguist-vendored`, and files
 * whose header carries a generated-code marker. All paths are absolute.
 */
export interface Exclusion {
  isExcludedPath(absolutePath: string): boolean;
  /** Whether the content is generated code, unless git attributes mark the file `-linguist-generated`. */
  isGeneratedCode(absolutePath: string, code: string): boolean;
}

/** Glob patterns relative to `root` (the directory of the config file that declared them). */
export interface ExcludePatterns {
  patterns: string[];
  root: string;
}

const generatedMarkerLineCount = 5;
// Meta's `@generated` convention (used by tree-sitter, Relay, and Buck) and the wording of Go's
// `// Code generated ... DO NOT EDIT.` convention, which protoc, Prisma, and others share.
const generatedTagPattern = /(?:^|[^\w@])@generated\b/u;
const doNotEditPattern = /\bgenerated\b.*\bdo not (?:edit|modify)\b/iu;

export function createExclusion(
  excludePatterns: ExcludePatterns,
  attributesByPath: ReadonlyMap<string, LinguistAttributes> = new Map(),
  gitPath: (file: string) => string = (file) => file
): Exclusion {
  const root = gitPath(excludePatterns.root);
  const patterns = excludePatterns.patterns.map(gitPath);
  return {
    isExcludedPath(file) {
      const absolutePath = gitPath(file);
      const attributes = attributesByPath.get(absolutePath);
      if (attributes?.generated === true || attributes?.vendored === true) {
        return true;
      }
      return matchesGlobs(root, absolutePath, patterns);
    },
    isGeneratedCode(absolutePath, code) {
      if (attributesByPath.get(gitPath(absolutePath))?.generated === false) {
        return false;
      }
      return code
        .split(/\r\n|\n|\r/u, generatedMarkerLineCount)
        .some((line) => generatedTagPattern.test(line) || doNotEditPattern.test(line));
    },
  };
}

/** Whether the absolute path, taken relative to `root`, matches any of the glob patterns. */
export function matchesGlobs(root: string, absolutePath: string, patterns: readonly string[]): boolean {
  const nativeRelativePath = path.relative(root, absolutePath);
  const relativePath = nativeRelativePath.split(path.sep).join('/');
  // Only a pattern spelling out `..` reaches outside the root: whether `*` and `**` match `..`
  // segments differs between runtimes (Node's matchesGlob says no, Bun's says yes). A path on
  // another Windows drive has no relative form, so path.relative returns it absolute.
  const outsideRoot = relativePath === '..' || relativePath.startsWith('../') || path.isAbsolute(nativeRelativePath);
  return patterns
    .map((pattern) => pattern.replace(/^(?:\.\/)+/u, ''))
    .some((pattern) => (!outsideRoot || pattern.startsWith('..')) && path.posix.matchesGlob(relativePath, pattern));
}

/** The exclusion that never excludes the given absolute paths (explicitly targeted files). */
export function keepPaths(exclusion: Exclusion, keptPaths: ReadonlySet<string>): Exclusion {
  return {
    isExcludedPath: (absolutePath) => !keptPaths.has(absolutePath) && exclusion.isExcludedPath(absolutePath),
    isGeneratedCode: (absolutePath, code) =>
      !keptPaths.has(absolutePath) && exclusion.isGeneratedCode(absolutePath, code),
  };
}

/**
 * The exclusion for the given absolute paths found under `directory`, with git attributes from
 * the enclosing repository (which apply to ignored files too); outside any repository only
 * patterns and markers apply.
 */
export async function loadExclusion(
  directory: string,
  excludePatterns: ExcludePatterns,
  absolutePaths: readonly string[]
): Promise<Exclusion> {
  let repoRoot;
  try {
    repoRoot = await realpath(await resolveRepoRoot(directory));
  } catch {
    return createExclusion(await canonicalizeRoot(excludePatterns));
  }
  const relativePaths = absolutePaths
    .map((absolutePath) => path.relative(repoRoot, absolutePath).split(path.sep).join('/'))
    .filter((relativePath) => relativePath !== '..' && !relativePath.startsWith('../'));
  return await loadRepositoryExclusion(repoRoot, relativePaths, excludePatterns);
}

/**
 * The exclusion for repository-relative `paths` of the canonical `repoRoot`, with git attributes
 * from the working tree.
 */
export async function loadRepositoryExclusion(
  repoRoot: string,
  paths: Iterable<string>,
  excludePatterns: ExcludePatterns,
  gitPath: (file: string) => string = (file) => file
): Promise<Exclusion> {
  const attributes = await readLinguistAttributes(repoRoot, paths);
  return createExclusion(
    await canonicalizeRoot(excludePatterns),
    new Map([...attributes].map(([relativePath, value]) => [gitPath(path.join(repoRoot, relativePath)), value])),
    gitPath
  );
}

/** Scanned paths are canonical, so a pattern root reached through a symbolic link must be too. */
async function canonicalizeRoot(excludePatterns: ExcludePatterns): Promise<ExcludePatterns> {
  return { ...excludePatterns, root: await realpath(excludePatterns.root).catch(() => excludePatterns.root) };
}
