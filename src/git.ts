import { isUtf8 } from 'node:buffer';
import { execFile, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { lstat } from 'node:fs/promises';
import path from 'node:path';
import { promisify } from 'node:util';

const execFileAsync = promisify(execFile);

/** Large enough for whole-file blobs; execFile's 1 MiB default truncates real sources. */
const maxOutputBytes = 512 * 1024 * 1024;

/** The head side of one region of a line diff: lines [headStart, headStart + headCount); a pure deletion has headCount 0. */
export interface LineHunk {
  headStart: number;
  headCount: number;
  /** The base lines the hunk deletes or replaces, from line `baseStart` of the base file on. */
  deletedLines?: readonly string[];
  baseStart?: number;
  /** Whether a deleted line is a `code-gauge-allow` directive; set by the check. */
  deletesDirective?: boolean;
}

/** One entry of the working tree's diff against the merge-base commit. */
export interface ChangedFile {
  status: 'added' | 'modified' | 'deleted' | 'renamed';
  /** Path at the merge-base, absent for added files; differs from headPath only for renames. */
  basePath?: string;
  /** Path in the working tree; for deleted files, the (now missing) base path. */
  headPath: string;
}

export async function resolveRepoRoot(directory: string): Promise<string> {
  const output = await runGit(directory, ['rev-parse', '--show-toplevel']);
  return output.slice(0, -1);
}

/** Whether git ignores the path or a directory above it (`git check-ignore` exits 1 otherwise). */
export async function isIgnored(repoRoot: string, path: string): Promise<boolean> {
  try {
    await execFileAsync('git', ['check-ignore', '--quiet', '--', path], { cwd: repoRoot });
    return true;
  } catch (error) {
    if ((error as { code?: unknown }).code === 1) return false;
    throw error;
  }
}

export async function resolveMergeBase(repoRoot: string, baseRef: string): Promise<string> {
  const output = await runGit(repoRoot, ['merge-base', baseRef, 'HEAD']);
  return output.trim();
}

export function matchesGitBlob(code: string, id: string): boolean {
  const header = `blob ${Buffer.byteLength(code)}\0`;
  return (
    createHash(id.length === 64 ? 'sha256' : 'sha1')
      .update(header)
      .update(code)
      .digest('hex') === id
  );
}

/**
 * Files whose working-tree content differs from the merge-base commit (staged or not), with
 * rename detection, plus untracked (non-ignored) files as additions.
 */
export async function listChangedFiles(repoRoot: string, mergeBase: string): Promise<ChangedFile[]> {
  const [files, untrackedOutput] = await Promise.all([
    listTrackedChanges(repoRoot, mergeBase),
    runGit(repoRoot, ['ls-files', '--others', '--exclude-standard', '-z']),
  ]);

  for (const path of untrackedOutput.split('\0')) {
    if (path !== '') {
      files.push({ status: 'added', headPath: path });
    }
  }
  return files;
}

type PathFilter = (file: string) => boolean;

interface GitScope {
  pathspec: string[];
  inScope: PathFilter;
}

async function listTrackedChanges(repoRoot: string, mergeBase: string, scope?: GitScope): Promise<ChangedFile[]> {
  const args = ['diff', '--name-status', '--find-renames', '-z', mergeBase];
  const { stdout } = await runGitWithStderr(
    repoRoot,
    scope ? ['--no-literal-pathspecs', ...args, ...scope.pathspec] : args
  );
  const files: ChangedFile[] = [];
  const parts = gitRecords(stdout, scope?.inScope);
  let index = 0;
  while (index < parts.length - 1) {
    const kind = (parts[index] as string).charAt(0);
    const pathCount = kind === 'R' || kind === 'C' ? 2 : 1;
    const changed = toChangedFile(kind, parts.slice(index + 1, index + 1 + pathCount));
    if (changed) {
      files.push(changed);
    }
    index += 1 + pathCount;
  }
  return files;
}

/** Undefined for unmerged (U) and unknown statuses, which have nothing to check. */
function toChangedFile(kind: string, paths: (string | undefined)[]): ChangedFile | undefined {
  const [first, second] = paths;
  if (!first) {
    return undefined;
  }
  switch (kind) {
    case 'R': {
      return !second ? undefined : { status: 'renamed', basePath: first, headPath: second };
    }
    // A copy is an addition: every line of the new path is new.
    case 'C': {
      return !second ? undefined : { status: 'added', headPath: second };
    }
    case 'A': {
      return { status: 'added', headPath: first };
    }
    case 'D': {
      return { status: 'deleted', basePath: first, headPath: first };
    }
    case 'M':
    case 'T': {
      return { status: 'modified', basePath: first, headPath: first };
    }
    default: {
      return undefined;
    }
  }
}

interface RepositoryFiles {
  files: Set<string>;
  links: Set<string>;
  warnings: string[];
  sparse: boolean;
}

interface ComparisonFiles extends RepositoryFiles {
  tree: Map<string, string>;
  renames: Map<string, string>;
  targetIsLink: boolean;
  hasReplacements: boolean;
}

export async function listComparisonFiles(root: string, prefix: string, mergeBase: string): Promise<ComparisonFiles> {
  // macOS Git can precompose arguments and directory entries, but not names already stored in trees.
  const compose = process.platform === 'darwin' && (await gitBoolean(root, 'core.precomposeUnicode', false));
  const gitPath = (file: string): string => (compose ? file.normalize('NFC') : file);
  if (prefix !== gitPath(prefix))
    throw new Error(`Use the Git spelling of the target: ${path.join(root, gitPath(prefix))}`);
  const inScope = (file: string): boolean => {
    const key = gitPath(file);
    if (prefix && key !== prefix && !key.startsWith(prefix + '/')) return false;
    if (file !== key) throw new Error(`Cannot compare ${file}: the stored path conflicts with core.precomposeUnicode.`);
    return true;
  };
  const scope = { pathspec: prefix ? ['--', `:(literal)${prefix}`] : [], inScope };
  const [listed, tree, renames, symlinks, replacements] = await Promise.all([
    listRepositoryFiles(root, scope),
    listRegularBlobsAt(root, mergeBase, inScope),
    listRenames(root, mergeBase, scope),
    gitBoolean(root, 'core.symlinks', true),
    runGit(root, ['replace', '--list']),
  ]);
  const target = listed.files.has(prefix) ? await lstat(path.join(root, prefix)) : undefined;
  // Git checks out links as ordinary files containing the destination on these filesystems.
  const files = symlinks ? listed.files : listed.files.difference(listed.links);
  const targetIsLink = !!target && (target.isSymbolicLink() || (target.isFile() && !files.has(prefix)));
  return { ...listed, files, tree, renames, targetIsLink, hasReplacements: replacements !== '' };
}

async function listRenames(root: string, mergeBase: string, scope: GitScope): Promise<Map<string, string>> {
  const renames = new Map<string, string>();
  for (const change of await listTrackedChanges(root, mergeBase, scope)) {
    if (change.status === 'renamed' && change.basePath) renames.set(change.basePath, change.headPath);
  }
  return renames;
}

async function listRegularBlobsAt(root: string, commit: string, inScope: PathFilter): Promise<Map<string, string>> {
  const { stdout } = await runGitWithStderr(root, ['ls-tree', '-rz', commit]);
  const tree = new Map<string, string>();
  for (const entry of gitRecords(stdout, inScope, true)) {
    if (!entry.startsWith('100')) continue;
    const separator = entry.indexOf('\t');
    const file = entry.slice(separator + 1);
    if (inScope(file)) tree.set(file, entry.slice('100644 blob '.length, separator));
  }
  return tree;
}

export type ReadBlob = (id: string) => Promise<string>;

export async function withBlobReader<T>(root: string, measure: (read: ReadBlob) => Promise<T>): Promise<T> {
  const git = spawn('git', ['cat-file', '--batch'], { cwd: root, stdio: ['pipe', 'pipe', 'inherit'] });
  const closed = once(git, 'close').catch(() => []);
  git.stdin.on('error', () => git.kill());
  const output = git.stdout[Symbol.asyncIterator]();
  try {
    // cat-file flushes each reply before waiting for the next ID. Keep only one request in flight.
    const result = await measure(async (id) => {
      git.stdin.write(id + '\n');
      return await readBatchBlob(output, id);
    });
    git.stdin.end();
    const { done } = await output.next();
    const [status] = await closed;
    if (!done || status !== 0) throw new Error('git cat-file --batch failed');
    return result;
  } finally {
    git.kill();
  }
}

async function readBatchBlob(output: AsyncIterator<Buffer>, id: string): Promise<string> {
  const next = async (): Promise<Buffer> => {
    const chunk = await output.next();
    if (chunk.done) throw new Error(`git cat-file stopped while reading ${id}`);
    return chunk.value;
  };
  let first = await next();
  while (!first.includes(10)) {
    if (first.length > 128) throw new Error(`Invalid Git blob header for ${id}`);
    first = Buffer.concat([first, await next()]);
  }
  const offset = first.indexOf(10) + 1;
  const [object, type, size] = first.toString('ascii', 0, offset - 1).split(' ');
  const length = Number(size);
  if (object !== id || type !== 'blob' || !Number.isSafeInteger(length) || length < 0 || length > maxOutputBytes)
    throw new Error(`Cannot read Git blob ${id}`);
  const chunks = [first.subarray(offset)];
  let bytes = first.length - offset;
  while (bytes <= length) {
    const chunk = await next();
    chunks.push(chunk);
    bytes += chunk.length;
  }
  const payload = Buffer.concat(chunks);
  if (bytes !== length + 1 || payload[length] !== 10) throw new Error(`Invalid Git blob boundary for ${id}`);
  return payload.toString('utf8', 0, length);
}

/**
 * Repository-relative paths git considers part of the project AND that exist in the working tree:
 * tracked files (minus worktree deletions) plus untracked non-ignored ones. `check` scans
 * exactly these, so local ignored artifacts (build output, generated copies) are neither measured
 * nor allowed to skew duplication detection.
 */
export async function listRepositoryFiles(repoRoot: string, scope?: GitScope): Promise<RepositoryFiles> {
  const { pathspec = [], inScope } = scope ?? {};
  const [{ stdout, stderr }, index, sparse] = await Promise.all([
    listWithDiagnostics(repoRoot, [
      '--no-literal-pathspecs',
      'ls-files',
      '--others',
      '--exclude-standard',
      '-z',
      ...pathspec,
    ]),
    runGitWithStderr(repoRoot, ['ls-files', '-v', '--stage', '--cached', '--deleted', '-z']),
    // Whatever the working tree holds, a sparse checkout may leave part of the project out.
    gitBoolean(repoRoot, 'core.sparseCheckout', false),
  ]);
  const files = new Set(gitRecords(stdout, inScope).filter((name) => name && inScope?.(name) !== false));
  const links = new Set<string>();
  const candidates = new Set<string>();
  for (const entry of gitRecords(index.stdout, inScope, true)) {
    const file = entry.slice(entry.indexOf('\t') + 1);
    if (!file || inScope?.(file) === false) continue;
    files.add(file);
    if (entry.startsWith('120000 ', 2)) links.add(file);
    // -v marks deleted entries R, skip-worktree S and assume-unchanged in lowercase.
    if (/^[RSa-z] /u.test(entry)) candidates.add(file);
  }
  // Git lists as deleted a path it cannot reach, and a skip-worktree path may still be on disk (a
  // file marked to ignore local edits): only a path that does not exist leaves the working tree,
  // so an inaccessible one stays to be reported as unmeasured.
  for (const relativePath of await listAbsentPaths(repoRoot, [...candidates])) {
    files.delete(relativePath);
  }
  // Git tracks no path through a symbolic link, yet a tracked path below a directory replaced by
  // one still resolves through it, and `--deleted` does not list it.
  const directories = await listSymbolicLinkDirectories(repoRoot, files);
  for (const file of files) {
    if (directories.some((directory) => file.startsWith(`${directory}/`))) files.delete(file);
  }
  // Git skips what it cannot list (an untracked directory it cannot open) with a warning: those
  // files are not git-visible, so the check passes the warning on instead of measuring them.
  // Verbatim as one block: a pathname git names in it may hold line breaks.
  const warnings = stderr === '' ? [] : [stderr.replace(/\n$/u, '')];
  return { files, links, warnings, sparse };
}

function gitRecords(output: Buffer, inScope?: PathFilter, hasMetadata = false): string[] {
  if (!inScope || isUtf8(output)) return output.toString().split('\0');
  // Empty fields for unrepresentable rename partners keep later records aligned.
  return output
    .toString('latin1')
    .split('\0')
    .map((record) => {
      const bytes = Buffer.from(record, 'latin1');
      if (isUtf8(bytes)) return bytes.toString();
      const name = hasMetadata ? record.slice(record.indexOf('\t') + 1) : record;
      const ancestors = [];
      for (const part of name.split('/')) {
        const segment = Buffer.from(part, 'latin1');
        if (!isUtf8(segment)) break;
        ancestors.push(segment.toString());
      }
      if (inScope(ancestors.join('/'))) throw new Error('Cannot compare Git paths that are not valid UTF-8.');
      return '';
    });
}

async function listWithDiagnostics(root: string, args: string[]): Promise<{ stdout: Buffer; stderr: string }> {
  const listing = await runGitWithStderr(root, args);
  if (!listing.stderr) return listing;
  // Traces from Git config and the environment share stderr with warnings about skipped paths.
  // Use a trace-free listing for both the paths and the diagnostics, without parsing either trace format.
  const env: NodeJS.ProcessEnv = { ...process.env, GIT_TRACE2: '0', GIT_TRACE2_PERF: '0', GIT_TRACE2_EVENT: '0' };
  for (const key of Object.keys(process.env)) {
    if (key.startsWith('GIT_TRACE')) env[key] = '0';
  }
  const quiet = await runGitWithStderr(root, args, env);
  if (listing.stderr !== quiet.stderr) {
    const diagnostics = new Set(quiet.stderr.split('\n'));
    for (const line of listing.stderr.split('\n')) {
      if (!diagnostics.has(line)) process.stderr.write(line + '\n');
    }
  }
  return quiet;
}

/**
 * The line hunks turning the merge-base blob at `basePath` into the working-tree file at
 * `headPath` (equal unless renamed), as `git diff` computes them for review.
 */
export async function listLineHunks(
  repoRoot: string,
  mergeBase: string,
  basePath: string,
  headPath: string
): Promise<LineHunk[]> {
  // Literal pathspecs: a name like `app/[slug]/page.tsx` must not glob-match other files.
  const paths = (basePath === headPath ? [headPath] : [basePath, headPath]).map((file) => `:(literal)${file}`);
  const output = await runGit(repoRoot, [
    // The algorithm and indent heuristic decide which lines count as added, so user config must
    // not change them; `-c` values an older git does not know are ignored rather than rejected.
    '-c',
    'diff.algorithm=myers',
    '-c',
    'diff.indentHeuristic=true',
    'diff',
    '--unified=0',
    // diff.interHunkContext would otherwise merge nearby hunks, and the unchanged lines between
    // them would count as added.
    '--inter-hunk-context=0',
    // A file git would show as binary (a `-diff` attribute, a NUL byte) must still yield hunks.
    '--text',
    '--no-color',
    '--no-ext-diff',
    '--no-textconv',
    '--find-renames',
    mergeBase,
    '--',
    ...paths,
  ]);
  const headers = [...output.matchAll(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,(\d+))? @@.*$/gmu)];
  return headers.map((match, index) => {
    const [header, baseStart, headStart, headCount] = match;
    const body = output.slice(match.index + header.length, headers[index + 1]?.index ?? output.length);
    return {
      headStart: Number(headStart),
      headCount: headCount === undefined ? 1 : Number(headCount),
      baseStart: Number(baseStart),
      deletedLines: body
        .split('\n')
        .filter((line) => line.startsWith('-'))
        // A CRLF file's lines keep their carriage return after splitting the diff on line feeds.
        .map((line) => line.slice(1).replace(/\r$/u, '')),
    };
  });
}

/** The content of a file at a commit. */
export async function readFileAt(repoRoot: string, commit: string, file: string): Promise<string> {
  return await runGit(repoRoot, ['show', `${commit}:${file}`]);
}

/** A file's `linguist-generated` / `linguist-vendored` attributes; undefined when unspecified. */
export interface LinguistAttributes {
  generated?: boolean;
  vendored?: boolean;
}

/**
 * The linguist attributes of repository-relative paths, from the working tree's `.gitattributes`.
 * Paths with neither attribute specified are omitted.
 */
export async function readLinguistAttributes(
  repoRoot: string,
  paths: Iterable<string>
): Promise<Map<string, LinguistAttributes>> {
  const input = [...paths].join('\0');
  if (input === '') {
    return new Map();
  }
  const output = await runGitWithInput(
    repoRoot,
    ['check-attr', '--stdin', '-z', 'linguist-generated', 'linguist-vendored'],
    input
  );
  const attributesByPath = new Map<string, LinguistAttributes>();
  const fields = output.split('\0');
  for (let index = 0; index + 2 < fields.length; index += 3) {
    const [file, attribute, value] = fields.slice(index, index + 3) as [string, string, string];
    const enabled = toAttributeFlag(value);
    if (enabled === undefined) {
      continue;
    }
    const attributes = attributesByPath.get(file) ?? {};
    if (attribute === 'linguist-generated') {
      attributes.generated = enabled;
    } else {
      attributes.vendored = enabled;
    }
    attributesByPath.set(file, attributes);
  }
  return attributesByPath;
}

/** Linguist reads `attr`/`attr=true` as set and `-attr`/`attr=false` as explicitly unset. */
function toAttributeFlag(value: string): boolean | undefined {
  if (value === 'set' || value === 'true') {
    return true;
  }
  if (value === 'unset' || value === 'false') {
    return false;
  }
  return undefined;
}

async function runGitWithInput(cwd: string, args: string[], input: string): Promise<string> {
  return await new Promise((resolve, reject) => {
    const child = spawn('git', args, { cwd });
    // git exiting before it reads all input (e.g. on a usage error) makes the write fail with
    // EPIPE; its exit code and stderr, reported on close, already describe the failure.
    child.stdin.on('error', () => {});
    const stdout: Buffer[] = [];
    const stderr: Buffer[] = [];
    child.stdout.on('data', (chunk: Buffer) => stdout.push(chunk));
    child.stderr.on('data', (chunk: Buffer) => stderr.push(chunk));
    child.on('error', reject);
    child.on('close', (code) => {
      if (code === 0) {
        resolve(Buffer.concat(stdout).toString('utf8'));
        return;
      }
      const message = Buffer.concat(stderr).toString('utf8').trim();
      reject(new Error(`git ${describeCommand(args)} failed${message ? `: ${message}` : ''}`));
    });
    child.stdin.end(input);
  });
}

async function runGit(cwd: string, args: string[]): Promise<string> {
  const { stdout } = await runGitWithStderr(cwd, args);
  return stdout.toString();
}

async function runGitWithStderr(
  cwd: string,
  args: string[],
  env: NodeJS.ProcessEnv = process.env
): Promise<{ stdout: Buffer; stderr: string }> {
  try {
    // A literal target selects one spelling even when Git defaults to case-insensitive pathspecs.
    if (args[0] === '--no-literal-pathspecs') env = { ...env, GIT_ICASE_PATHSPECS: '0' };
    const { stdout, stderr } = await execFileAsync('git', args, {
      cwd,
      env,
      maxBuffer: maxOutputBytes,
      encoding: 'buffer',
    });
    return { stdout, stderr: stderr.toString() };
  } catch (error) {
    const stderr = (error as { stderr?: Buffer }).stderr?.toString().trim();
    throw new Error(`git ${describeCommand(args)} failed${stderr ? `: ${stderr}` : ''}`);
  }
}

/** The subcommand and its first argument, skipping leading `-c key=value` overrides. */
function describeCommand(args: readonly string[]): string {
  let start = 0;
  while (args[start] === '-c') {
    start += 2;
  }
  return args.slice(start, start + 2).join(' ');
}

async function gitBoolean(repoRoot: string, key: string, fallback: boolean): Promise<boolean> {
  try {
    const { stdout } = await execFileAsync('git', ['config', '--bool', '--get', key], {
      cwd: repoRoot,
      encoding: 'utf8',
    });
    return stdout.trim() === 'true';
  } catch (error) {
    // Exit status 1: the key is not set.
    if ((error as { code?: unknown }).code === 1) return fallback;
    throw error;
  }
}

/**
 * The paths that do not exist, probing a path below a directory already found missing no further
 * and each directory at most once, so the paths a sparse checkout or a deletion leaves out cost one
 * probe per missing directory, not per file.
 */
async function listAbsentPaths(repoRoot: string, relativePaths: readonly string[]): Promise<string[]> {
  const absentDirectories = new Set<string>();
  const presentDirectories = new Set<string>();
  const isBelowAbsent = (relativePath: string): boolean => {
    for (
      let directory = path.posix.dirname(relativePath);
      directory !== '.';
      directory = path.posix.dirname(directory)
    ) {
      if (absentDirectories.has(directory)) {
        return true;
      }
    }
    return false;
  };
  const absent: string[] = [];
  for (const relativePath of relativePaths) {
    if (!isBelowAbsent(relativePath) && !(await isAbsent(path.join(repoRoot, relativePath)))) {
      continue;
    }
    absent.push(relativePath);
    // Record the highest missing ancestor so the paths below it need no probe, and the present
    // directories so the paths beside it probe their parent once.
    let directory = path.posix.dirname(relativePath);
    while (
      directory !== '.' &&
      !presentDirectories.has(directory) &&
      !absentDirectories.has(directory) &&
      !isBelowAbsent(directory)
    ) {
      if (!(await isAbsent(path.join(repoRoot, directory)))) {
        presentDirectories.add(directory);
        break;
      }
      absentDirectories.add(directory);
      directory = path.posix.dirname(directory);
    }
  }
  return absent;
}

async function isAbsent(file: string): Promise<boolean> {
  return await lstat(file).then(
    () => false,
    (error: unknown) => ['ENOENT', 'ENOTDIR'].includes((error as NodeJS.ErrnoException).code ?? '')
  );
}

/** The directories holding listed files that are symbolic links in the working tree, each inspected once. */
async function listSymbolicLinkDirectories(repoRoot: string, files: ReadonlySet<string>): Promise<string[]> {
  const directories = new Set<string>();
  for (const file of files) {
    const segments = file.split('/');
    for (let count = 1; count < segments.length; count++) {
      directories.add(segments.slice(0, count).join('/'));
    }
  }
  const links = await Promise.all(
    [...directories].map(async (directory) => {
      const stats = await lstat(path.join(repoRoot, directory)).catch(() => {});
      return stats?.isSymbolicLink() ? [directory] : [];
    })
  );
  return links.flat();
}
