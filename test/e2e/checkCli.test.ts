import { spawnSync } from 'node:child_process';
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest';

// These tests exercise `code-gauge check` (built by test/helpers/globalSetup.ts) as a real
// subprocess against a real git repository.

const cliPath = path.join(import.meta.dirname, '..', '..', 'dist', 'cli.js');

interface CliResult {
  status: number;
  stdout: string;
  stderr: string;
}

function runCheck(args: string[], cwd = repoDir): CliResult {
  return runCli(['check', ...args], cwd);
}

function runCli(args: string[], cwd = repoDir): CliResult {
  const result = spawnSync(process.execPath, [cliPath, ...args], {
    cwd,
    encoding: 'utf8',
    timeout: 60_000,
  });
  if (result.error) {
    throw new Error(`Failed to run the CLI (${args.join(' ')}): ${result.error.message}`);
  }
  return { status: result.status ?? -1, stdout: result.stdout, stderr: result.stderr };
}

/** Whether the check reports a violation of either level; the exit code only tells errors. */
function hasViolations(args: string[]): boolean {
  const { status, stdout } = runCheck(args);
  expect([0, 1]).toContain(status);
  return stdout.startsWith('Threshold violations');
}

function runGit(args: string[]): void {
  const result = spawnSync('git', args, { cwd: repoDir, encoding: 'utf8', timeout: 30_000 });
  if (result.status !== 0) {
    throw new Error(`git ${args.join(' ')} failed:\n${result.stdout}\n${result.stderr}`);
  }
}

function gitOutput(args: string[], input?: string | Buffer): string {
  return spawnSync('git', args, { cwd: repoDir, encoding: 'utf8', input }).stdout;
}

function readSource(relativePath: string): string {
  return readFileSync(path.join(repoDir, relativePath), 'utf8');
}

function writeSource(relativePath: string, content: string): void {
  mkdirSync(path.dirname(path.join(repoDir, relativePath)), { recursive: true });
  writeFileSync(path.join(repoDir, relativePath), content);
}

const baseConfig = { rules: { duplicateLines: { warn: 10 }, functionNestingDepth: { warn: 4 } } };

function writeConfig(config: unknown): void {
  writeSource('code-gauge.config.json', JSON.stringify(config));
}

const calc = `export function total(items: number[]): number {
  let sum = 0;
  for (const item of items) {
    sum += item;
  }
  return sum;
}
`;

// `decide` (lines 1-21) exceeds the warning limits of cognitive complexity and, under `baseConfig`,
// nesting depth; `identity` (lines 23-26) exceeds none.
const legacy = `export function decide(a: number, b: number, c: number, d: number): number {
  if (a > 0) {
    if (b > 0) {
      if (c > 0) {
        if (d > 0) {
          if (a > b) {
            return 1;
          }
        }
      }
    }
  }
  if (b > 1) { return 2; }
  if (c > 1) { return 3; }
  if (d > 1) { return 4; }
  if (a > 2 && b > 2) { return 5; }
  if (a > 3 || b > 3) { return 6; }
  if (c > 3 && d > 3) { return 7; }
  const fallback = 0;
  return fallback;
}

export function identity(value: number): number {
  const same = value;
  return same;
}
`;

// A 12-line function, long enough for a copy to be a duplicated block under `baseConfig`.
function reportFunction(name: string): string {
  return `export function ${name}(items: number[]): number {
  let sum = 0;
  for (const item of items) {
    sum += item * 2 + Math.max(item, 0) - Math.min(item, 1);
  }
  const scaled = sum * 3 + Math.abs(sum) + Math.sign(sum);
  const shifted = scaled + sum - Math.round(scaled / 7);
  const clamped = Math.min(Math.max(shifted, -1000), 1000);
  const rounded = Math.round(clamped * 100) / 100;
  const weighted = rounded * 0.5 + scaled * 0.25 + sum * 0.25;
  return weighted + shifted + scaled + sum;
}
`;
}

// Structurally different from reportFunction, so the two never match each other.
function otherFunction(name: string): string {
  return `export function ${name}(text: string, width: number): string[] {
  const words = text.split(' ').filter((word) => word.length > 0);
  const lines: string[] = [];
  let current = '';
  for (const word of words) {
    const candidate = current === '' ? word : current + ' ' + word;
    if (candidate.length > width && current !== '') {
      lines.push(current.padEnd(width, ' '));
      current = word;
    } else { current = candidate; }
  }
  return current === '' ? lines : [...lines, current.padEnd(width, ' ')];
}
`;
}

/** Three wrappers: the first two share their middle lines exactly, the last two resemble each other as wholes. */
const wrapperFunctions = `export function withFrame(Frame: FrameComponent, options?: { staff: boolean }): FrameHandler {
  return async function HandleFrame(request) {
    const session = await readSessionOrRedirect();
    const owner = session.owner;
    const route = await request.route;
    const account = { id: owner.id, name: owner.name };
    const text = translate(pickLocale(route.locale));
    if (options?.staff && !isStaff(session)) {
      return text.errors.staffOnly();
    }

    const teamId = 'teamId' in route && typeof route.teamId === 'string' ? route.teamId : undefined;
    const role = await queryRole(session.owner, teamId);

    return (
      <Frame account={account} role={role} route={route} session={session} text={text}>
        {request.children}
      </Frame>
    );
  };
}

export function withMember(View: ViewComponent, options?: { staff: boolean }): Handler {
  return async function HandleMember(request) {
    const session = await readSessionOrRedirect();
    const owner = session.owner;
    const [route, query] = await Promise.all([request.route, request.query]);
    const account = { id: owner.id, name: owner.name };
    const text = translate(pickLocale(route.locale));
    if (options?.staff && !isStaff(session)) {
      return text.errors.staffOnly();
    }

    const teamId = 'teamId' in route && typeof route.teamId === 'string' ? route.teamId : undefined;
    const role = await queryRole(session.owner, teamId);

    return (
      <View
        account={account}
        query={query}
        role={role}
        route={route}
        session={session}
        text={text}
      />
    );
  };
}

export function withVisitor(View: VisitorViewComponent): VisitorHandler {
  return async function HandleVisitor(request) {
    const session = (await readSession()) ?? undefined;
    const owner = session?.owner;
    const [route, query] = await Promise.all([request.route, request.query]);
    const account = owner ? { id: owner.id, name: owner.name } : undefined;
    const text = translate(pickLocale(route.locale));

    const teamId = 'teamId' in route && typeof route.teamId === 'string' ? route.teamId : undefined;
    const role = owner ? await queryRole(owner, teamId) : Role.None;

    return (
      <View
        account={account ?? undefined}
        query={query}
        role={role}
        route={route}
        session={session}
        text={text}
      />
    );
  };
}
`;

/** Three functions: the first holds, back to back, a part the second repeats and a part the third repeats. */
const stitchedFunctions = `export async function syncAccount(client: Client, accountId: string): Promise<Report> {
  const account = await client.accounts.fetch(accountId);
  const invoices = await client.invoices.list({ account: account.id, status: 'open' });
  const overdue = invoices.filter((invoice) => invoice.dueAt < Date.now());
  const balance = overdue.reduce((sum, invoice) => sum + invoice.amount, 0);
  const contact = account.contacts.find((entry) => entry.primary) ?? account.contacts[0];
  const reminder = buildReminder(contact, balance, account.locale);
  await client.mail.send(contact.address, reminder.subject, reminder.body);
  const receipt = await client.audit.record('reminder', account.id, balance);
  const history = await client.audit.list({ account: account.id, limit: 20 });
  const repeated = history.filter((entry) => entry.kind === 'reminder').length;
  return { balance, receipt, repeated };
}

export async function remindContact(client: Client, contactId: string): Promise<void> {
  const profile = await client.contacts.fetch(contactId);
  const account = await client.accounts.fetch(profile.accountId);
  const invoices = await client.invoices.list({ account: account.id, status: 'unpaid', sort: 'dueAt' });
  const overdue = invoices.filter((invoice) => invoice.dueAt < Date.now());
  const balance = overdue.reduce((sum, invoice) => sum + invoice.amount * invoice.rate, 0);
  const contact = account.contacts.find((entry) => entry.primary) ?? account.contacts[0];
  logger.info('balance computed', profile.id, contact.id, balance);
}

export async function auditAccount(client: Client, token: Token): Promise<Report> {
  const session = await client.sessions.open(token);
  const account = session.account;
  const balance = session.balance;
  const reminder = buildReminder(account.owner, balance, account.locale);
  await client.mail.send(account.owner.address, reminder.subject, reminder.body);
  const receipt = await client.audit.record('reminder', account.id, balance);
  const history = await client.audit.list({ account: account.id, limit: 50, order: 'desc' });
  const repeated = history.filter((entry) => entry.kind === 'reminder').length;
  return { balance, receipt, repeated };
}
`;

/** One function whose \`else if\` branches are copies of each other, each sharing a line with the next. */
const branchChain = `export async function dispatch(kind: string, context: Context) {
  ${['alpha', 'beta', 'gamma']
    .map(
      (kind) => `if (kind === '${kind}') {
    const record = await loadRecord(context, '${kind}Key');
    const owner = record.owner ?? context.fallbackOwner;
    const amount = record.entries.reduce((sum, entry) => sum + entry.amount, 0);
    const label = formatLabel(owner.name, amount, context.locale);
    const tags = record.tags.filter((tag) => tag.visible).map((tag) => tag.name);
    await notify(owner, { amount, label, tags });
    audit.push({ amount, kind, label, owner: owner.id });
    return { amount, label, owner, tags };
  }`
    )
    .join(' else ')}
  return undefined;
}
`;

/** `legacy` with directives allowing the warnings of `decide`. */
function allowDecide(): string {
  return `// code-gauge-allow functionCognitiveComplexity -- each branch is a documented rule\n// code-gauge-allow functionNestingDepth -- the rules nest as the spec does\n${legacy}`;
}

/** The report of a check of a directory outside a git repository that holds the given files. */
function checkProject(args: string[], files: Record<string, string>): string {
  const dir = mkdtempSync(path.join(os.tmpdir(), 'code-gauge-check-project-'));
  try {
    writeFileSync(path.join(dir, 'code-gauge.config.json'), '{}');
    for (const [name, content] of Object.entries(files)) {
      writeFileSync(path.join(dir, name), content);
    }
    return runCheck([...args, dir], dir).stdout;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

let repoDir: string;

// chmod 000 does not stop root from reading, so the unreadable-file case is skipped there.
const runAsRoot = typeof process.getuid === 'function' && process.getuid() === 0;

beforeAll(() => {
  repoDir = mkdtempSync(path.join(os.tmpdir(), 'code-gauge-check-'));
  runGit(['init', '-q', '-b', 'main']);
  runGit(['config', 'user.email', 'test@example.com']);
  runGit(['config', 'user.name', 'test']);
  // git init records whether the filesystem keeps the executable bit; the mode-change case needs it.
  runGit(['config', 'core.fileMode', 'true']);
  // A config at the repo root bounds the ancestor config search; its limits let the small fixtures
  // below violate.
  writeConfig(baseConfig);
  writeSource('src/calc.ts', calc);
  writeSource('src/legacy.ts', legacy);
  writeSource('src/report.ts', reportFunction('reportTotal'));
  writeSource('src/summary.ts', reportFunction('summarize'));
  runGit(['add', '-A']);
  runGit(['commit', '-q', '-m', 'base']);
});

afterEach(() => {
  // A test that commits on a branch is undone here, so a failed assertion cannot leave it behind.
  runGit(['checkout', '-q', '-f', '-B', 'feature']);
  runGit(['checkout', '-q', '-f', 'main']);
  runGit(['branch', '-q', '-D', 'feature']);
  runGit(['clean', '-fdxq']);
});

afterAll(() => {
  rmSync(repoDir, { recursive: true, force: true });
});

describe('code-gauge diff', () => {
  afterEach(() => {
    vi.unstubAllEnvs();
  });

  it('excludes link placeholders but measures a directory replacing one before staging', () => {
    symlinkSync('calc.ts', path.join(repoDir, 'src/alias.ts'));
    runGit(['add', 'src/alias.ts']);
    runGit(['config', 'core.symlinks', 'false']);
    try {
      rmSync(path.join(repoDir, 'src/alias.ts'));
      runGit(['checkout-index', '--', 'src/alias.ts']);
      expect(runCli(['diff', '--base', 'HEAD', 'src/alias.ts']).stderr).toContain('symbolic link');
      const result = runCli(['diff', '--base', 'HEAD', 'src', '--json']);
      expect(JSON.parse(result.stdout)).toMatchObject({ production: { totalChangedFiles: 0 } });
      rmSync(path.join(repoDir, 'src/alias.ts'));
      writeSource('src/alias.ts/index.ts', calc);
      const replacement = runCli(['diff', '--base', 'HEAD', 'src/alias.ts', '--json']);
      expect(JSON.parse(replacement.stdout)).toMatchObject({ production: { delta: { fileCount: 1 } } });
    } finally {
      runGit(['config', 'core.symlinks', 'true']);
    }
  });

  it('keeps Git tracing separate from scan failures', () => {
    vi.stubEnv('GIT_TRACE', '1');
    const result = runCli(['diff', '--base', 'HEAD', 'src', '--json']);
    expect(result.status, result.stderr).toBe(0);
    expect(result.stderr).toContain('ls-files');
    expect(JSON.parse(result.stdout)).toMatchObject({ production: { after: { fileCount: 4 } } });
  });

  it('uses the linked package config on both sides and fails if its destination disappears', () => {
    writeSource('preset.json', JSON.stringify({ exclude: ['legacy.ts'] }));
    symlinkSync('../preset.json', path.join(repoDir, 'src/code-gauge.config.json'));
    writeSource('src/legacy.ts', calc);
    const result = runCli(['diff', '--base', 'HEAD', 'src', '--json']);
    expect(JSON.parse(result.stdout)).toMatchObject({
      production: { before: { fileCount: 3 }, after: { fileCount: 3 }, totalChangedFiles: 0 },
    });
    rmSync(path.join(repoDir, 'preset.json'));
    const missing = runCli(['diff', '--base', 'HEAD', 'src', '--json']);
    expect(missing.status).not.toBe(0);
    expect(missing.stderr).toContain('code-gauge.config.json');
  });

  it.skipIf(process.platform === 'win32')('preserves spaces at the end of the checkout path', () => {
    const checkout = repoDir + ' ';
    renameSync(repoDir, checkout);
    try {
      const result = runCli(['diff', '--base', 'HEAD', 'src', '--json'], checkout);
      expect(result.status, result.stderr).toBe(0);
      expect(JSON.parse(result.stdout)).toMatchObject({ production: { before: { fileCount: 4 } } });
    } finally {
      renameSync(checkout, repoDir);
    }
  });

  it('uses the current checkout even when the target points to another one', () => {
    const result = runCli(['diff', '--base', 'HEAD', import.meta.dirname]);
    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain('outside the current checkout');
  });

  it('rejects a link with no base sources instead of reporting an empty comparison', () => {
    symlinkSync('src', path.join(repoDir, 'alias'));
    const result = runCli(['diff', '--base', 'HEAD', 'alias']);
    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain('symbolic link');
  });

  it('pairs bracketed renames in literal mode without reading other packages through clean filters', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource('src/[slug]/page.ts', calc);
    writeSource('.gitattributes', 'src/other.ts filter=broken');
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'source']);
    runGit(['mv', 'src/[slug]/page.ts', 'src/[slug]/moved.ts']);
    runGit(['mv', 'src/legacy.ts', 'src/other.ts']);
    writeSource('src/other.ts', calc);
    vi.stubEnv('GIT_CONFIG_COUNT', '2');
    vi.stubEnv('GIT_CONFIG_KEY_0', 'filter.broken.clean');
    vi.stubEnv('GIT_CONFIG_VALUE_0', 'false');
    vi.stubEnv('GIT_CONFIG_KEY_1', 'filter.broken.required');
    vi.stubEnv('GIT_CONFIG_VALUE_1', 'true');
    vi.stubEnv('GIT_LITERAL_PATHSPECS', '1');
    const result = runCli(['diff', '--base', 'HEAD', 'src/[slug]', '--json']);
    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({ production: { after: { fileCount: 1 }, totalChangedFiles: 0 } });
  });

  it.each(['true', 'false'])('applies nested exclusions to stored Git paths with precomposition=%s', (compose) => {
    runGit(['checkout', '-q', '-b', 'feature']);
    const directory = 'café';
    const diskName = process.platform === 'darwin' ? directory.normalize('NFD') : directory;
    writeSource(`${diskName}/file.ts`, calc);
    writeSource(`${directory}/legacy.ts`, legacy);
    writeSource(`${directory}/code-gauge.config.json`, JSON.stringify({ exclude: ['legacy.ts'] }));
    runGit(['-c', 'core.precomposeUnicode=true', 'add', '-A']);
    runGit(['commit', '-q', '-m', 'source']);
    expect(path.basename(realpathSync.native(path.join(repoDir, directory)))).toBe(diskName);
    expect(gitOutput(['ls-tree', '-rz', '--name-only', 'HEAD']).split('\0')).toContain(`${directory}/legacy.ts`);
    stubPrecomposition(compose);
    for (const remove of [false, true]) {
      if (remove) rmSync(path.join(repoDir, directory, 'legacy.ts'));
      const config = remove ? ['--config', `${directory}/code-gauge.config.json`] : [];
      const result = runCli(['diff', '--base', 'HEAD', directory, '--json', ...config]);
      expect(result.status, result.stderr).toBe(0);
      expect(JSON.parse(result.stdout)).toMatchObject({
        production: { before: { fileCount: 1 }, after: { fileCount: 1 }, totalChangedFiles: 0 },
      });
    }
  });

  it('rejects incompatible Git names only where precomposition applies', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    const directory = 'cafe\u0301';
    writeSource(`${directory}/file.ts`, calc);
    runGit(['-c', 'core.precomposeUnicode=false', 'add', '-A']);
    runGit(['commit', '-q', '-m', 'source']);
    writeSource('.gitignore', '*.ts\n');
    stubPrecomposition('true');
    const args = ['diff', '--base', 'HEAD', '--json'];
    if (process.platform !== 'darwin') {
      expect(runCli([...args, directory]).status).toBe(0);
      expect(runCli([...args, directory.normalize()]).status).not.toBe(0);
      return;
    }
    expect(runCli([...args, directory]).stderr).toContain('Git spelling');
    expect(runCli([...args, directory.normalize()]).stderr).toContain('core.precomposeUnicode');
    expect(runCli([...args, 'src']).status).toBe(0);
    runGit(['-c', 'core.precomposeUnicode=false', 'rm', '-r', '--', directory]);
    expect(runCli([...args, '.']).stderr).toContain('core.precomposeUnicode');
  });

  it('rejects an unsupported explicit file instead of reporting zero changes', () => {
    writeSource('notes.md', 'Hello');
    const result = runCli(['diff', '--base', 'HEAD', 'notes.md']);
    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain('notes.md: no measurable source');
  });

  it.skipIf(runAsRoot).each([
    ['code-gauge.config.json', JSON.stringify({ exclude: ['legacy.ts'] })],
    ['.gitattributes', 'legacy.ts linguist-vendored\n'],
  ])('refuses to credit excluded deletions when src/%s is unreadable', (name, content) => {
    writeSource(`src/${name}`, content);
    rmSync(path.join(repoDir, 'src/legacy.ts'));
    chmodSync(path.join(repoDir, 'src', name), 0o000);
    const result = runCli(['diff', '--base', 'HEAD', 'src', '--json']);
    expect(result.status).not.toBe(0);
    expect(result.stdout).toBe('');
    expect(result.stderr).toContain(name);
  });

  it.skipIf(runAsRoot)('fails only when the unreadable directory is within the comparison', () => {
    writeSource('private/local.ts', calc);
    writeSource('private/branch/tracked.ts', legacy);
    runGit(['add', 'private/branch/tracked.ts']);
    const directory = path.join(repoDir, 'private');
    chmodSync(directory, 0o000);
    try {
      expect(runCli(['diff', '--base', 'HEAD', 'src']).status).toBe(0);
      expect(runCli(['diff', '--base', 'HEAD']).status).not.toBe(0);
      writeSource('.gitignore', '/private/\n');
      writeSource('preset.json', JSON.stringify({ exclude: ['private/**'] }));
      const result = runCli(['diff', '--base', 'HEAD', '--config', 'preset.json', '--json']);
      expect(result.status, result.stderr).toBe(0);
      expect(JSON.parse(result.stdout)).toMatchObject({ production: { totalChangedFiles: 0 } });
    } finally {
      chmodSync(directory, 0o755);
    }
  });

  it.each(['shared', '.'])('keeps the Git paths below a directory replaced by a link to %s', (destination) => {
    renameSync(path.join(repoDir, 'src'), path.join(repoDir, 'shared'));
    symlinkSync(destination, path.join(repoDir, 'src'));
    runGit(['add', '-A']);
    const result = runCli(['diff', '--base', 'HEAD', 'src', '--json']);
    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({
      target: 'src',
      production: { before: { fileCount: 4 }, after: { fileCount: 0 } },
    });
    expect(runCli(['diff', '--base', 'HEAD', 'src/calc.ts']).status).not.toBe(0);
  });

  it('anchors explicit exclusions to the checkout directories searched from the target', () => {
    writeSource('preset.json', JSON.stringify({ exclude: ['src/legacy.ts'] }));
    writeSource('src/preset.json', JSON.stringify({ exclude: ['legacy.ts'] }));
    symlinkSync('src', path.join(repoDir, 'alias'));
    rmSync(path.join(repoDir, 'src/legacy.ts'));
    const args = ['diff', '--base', 'HEAD', '--json', '--config'];
    expect(runCli([...args, '', 'src']).stderr).toContain('Cannot read config file');
    for (const preset of ['preset.json', 'src/preset.json']) {
      const result = runCli([...args, preset, 'src']);
      expect(JSON.parse(result.stdout)).toMatchObject({ production: { totalChangedFiles: 0 } });
    }
    expect(runCli([...args, 'alias/preset.json', 'src']).stderr).toContain('direct Git path');
    expect(runCli([...args, 'src/preset.json', '.']).stderr).toContain('direct Git path');
    writeSource('src/preset.json', '{}');
    expect(runCli([...args, 'src/preset.json', '.']).status).toBe(0);
    mkdirSync(path.join(repoDir, 'src/active'));
    symlinkSync('src/active', path.join(repoDir, 'current'));
    const viaParent = runCli([...args, 'current/../preset.json', 'src']);
    expect(JSON.parse(viaParent.stdout)).toMatchObject({ production: { delta: { fileCount: -1 } } });
    writeSource('src/preset.json', JSON.stringify({ exclude: ['legacy.ts'] }));
    expect(runCli([...args, 'current/../preset.json', '.']).stderr).toContain('direct Git path');
  });

  it('rejects undecodable Git paths only inside the selected scope', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    const blob = gitOutput(['hash-object', '-w', '--stdin'], calc).trim();
    const records = [0xe8, 0xe9].map((byte) =>
      Buffer.concat([Buffer.from(`100644 ${blob}\told/caf`), Buffer.from([byte]), Buffer.from('.ts\0')])
    );
    records.push(Buffer.concat([Buffer.from(`100644 ${blob}\tcafe\u0301/caf`), Buffer.from([0xe9, 0])]));
    gitOutput(['update-index', '-z', '--index-info'], Buffer.concat(records));
    runGit(['commit', '-q', '-m', 'legacy paths']);
    runGit(['-c', 'core.precomposeUnicode=false', 'rm', '-r', '--cached', 'old', 'cafe\u0301']);
    runGit(['commit', '-q', '-m', 'remove legacy paths']);
    writeSource('src/caf\uFFFD.ts', calc);
    const args = ['diff', '--base', 'HEAD^', '--json'];
    stubPrecomposition('true');
    expect(runCli([...args, 'old']).stderr).toContain('not valid UTF-8');
    if (process.platform === 'darwin') expect(runCli([...args, 'café']).stderr).toContain('core.precomposeUnicode');
    const valid = runCli([...args, 'src/caf\uFFFD.ts']);
    expect(JSON.parse(valid.stdout)).toMatchObject({ production: { delta: { fileCount: 1 } } });
  });

  it('reads the same replacement blob for unchanged and edited working files', () => {
    const original = gitOutput(['rev-parse', 'HEAD:src/calc.ts']).trim();
    const replacement = gitOutput(['hash-object', '-w', '--stdin'], legacy).trim();
    runGit(['replace', original, replacement]);
    try {
      for (const source of [calc, calc + '\n']) {
        writeSource('src/calc.ts', source);
        const result = runCli(['diff', '--base', 'HEAD', 'src/calc.ts', '--json']);
        expect(JSON.parse(result.stdout)).toMatchObject({ production: { before: { maxCognitiveComplexity: 24 } } });
      }
    } finally {
      runGit(['replace', '-d', original]);
    }
  });

  it('reads deleted Git blobs by byte length across empty and multibyte sources', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource('deleted/empty.ts', '');
    writeSource('deleted/large.ts', `// ${'山'.repeat(100_000)}\n${calc}`);
    writeSource('deleted/last.ts', legacy);
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'source']);
    rmSync(path.join(repoDir, 'deleted'), { recursive: true });
    const result = runCli(['diff', '--base', 'HEAD', 'deleted', '--json']);
    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({ production: { delta: { fileCount: -3, functionCount: -3 } } });
  });

  it('reads the base independently when Git suppresses working-tree changes', () => {
    runGit(['update-index', '--skip-worktree', 'src/calc.ts']);
    runGit(['update-index', '--assume-unchanged', 'src/legacy.ts']);
    try {
      rmSync(path.join(repoDir, 'src/calc.ts'));
      writeSource('src/legacy.ts', 'export const value = 1;');
      const result = runCli(['diff', '--base', 'HEAD', 'src', '--json']);
      expect(JSON.parse(result.stdout)).toMatchObject({
        production: {
          before: { fileCount: 4, maxCognitiveComplexity: 24 },
          after: { fileCount: 3, maxCognitiveComplexity: 1 },
        },
      });
    } finally {
      runGit(['update-index', '--no-skip-worktree', 'src/calc.ts']);
      runGit(['update-index', '--no-assume-unchanged', 'src/legacy.ts']);
    }
  });

  it('counts a lost clone in its unchanged partner, separates untracked tests and pairs a renamed function', () => {
    writeConfig({ ...baseConfig, rank: { top: 1 } });
    runGit(['mv', 'src/calc.ts', 'src/moved.ts']);
    runGit(['mv', 'src/summary.ts', 'src/summary.test.ts']);
    writeSource('src/added.ts', 'export function added() { return 1; }');
    writeSource('src/extra.test.ts', 'export function testReport() { return 0; }');
    const result = runCli(['diff', '--base', 'HEAD', 'src', '--json']);
    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({
      production: {
        before: { fileCount: 4, duplicatedLineCount: 24 },
        after: { fileCount: 4, duplicatedLineCount: 0 },
        delta: { decisionPoints: -1, duplicatedLineCount: -24, functionCount: 0 },
        totalChangedFiles: 3,
        fileChanges: [
          { file: 'src/summary.ts', delta: { fileCount: -1, duplicatedLineCount: -12 } },
          { file: 'src/added.ts', delta: { fileCount: 1 } },
          { file: 'src/report.ts', delta: { fileCount: 0, duplicatedLineCount: -12 } },
        ],
        totalChangedFunctions: 2,
        changes: [{ before: { name: 'summarize' } }, { after: { name: 'added' } }],
      },
      tests: { delta: { fileCount: 2, functionCount: 2, duplicatedLineCount: 0 } },
    });
  });

  it('compares a deleted target and includes unstaged edits without charging extra decisions for helper functions', () => {
    writeConfig({ ...baseConfig, exclude: ['src/**'] });
    rmSync(path.join(repoDir, 'src/legacy.ts'));
    writeSource('src/calc.ts', calc + 'export function helper(){return 0;}');
    const deleted = runCli(['diff', '--base', 'HEAD', 'src/legacy.ts']);
    expect(deleted.stdout).toContain('src/legacy.ts: fileCount -1, functionCount -2');
    expect(deleted.stdout).toContain('removed src/legacy.ts:1 decide');
    const edited = runCli(['diff', '--base', 'HEAD', 'src/calc.ts', '--json']);
    expect(JSON.parse(edited.stdout)).toMatchObject({ production: { delta: { decisionPoints: 0, functionCount: 1 } } });
    expect(runCli(['diff', '--base', 'missing-ref']).status).not.toBe(0);
    rmSync(path.join(repoDir, 'src'), { recursive: true });
    const cwd = path.join(repoDir, 'pkg');
    mkdirSync(cwd);
    const blocked = runCli(['diff', '--base', 'HEAD', '../src/legacy.ts'], cwd);
    expect(blocked.status).not.toBe(0);
    const target = path.join(gitOutput(['rev-parse', '--show-toplevel']).trim(), 'src');
    expect(blocked.stderr).toContain(`target ${target} directly`);
    writeConfig(baseConfig);
    expect(runCli(['diff', '--base', 'HEAD', target], cwd).stdout).toContain('removed src/legacy.ts:1 decide');
    writeSource('src', 'replacement');
    const removed = runCli(['diff', '--base', 'HEAD', 'src', '--json']);
    expect(JSON.parse(removed.stdout)).toMatchObject({ production: { delta: { fileCount: -4 } } });
  });
});

function stubPrecomposition(compose: string): void {
  vi.stubEnv('GIT_CONFIG_COUNT', '1');
  vi.stubEnv('GIT_CONFIG_KEY_0', 'core.precomposeUnicode');
  vi.stubEnv('GIT_CONFIG_VALUE_0', compose);
}

describe('code-gauge check', () => {
  it('reports every violation of the project, one line each, with one hint per violated metric', () => {
    const result = runCheck([]);
    expect(result.status).toBe(0);
    expect(result.stdout)
      .toBe(`Threshold violations: 0 errors, 3 warnings (1 functions, 0 files, 2 duplicated blocks) (4 files, 5 functions checked).
warning: src/legacy.ts:1-21 decide: cognitive complexity 24 (max 15; largest parts L4-10 12, L16 2, L17 2), nesting depth 5 (max 4)
warning: src/report.ts:1-12: duplicated lines 12 (max 9), also at src/summary.ts:1-12
warning: src/summary.ts:1-12: duplicated lines 12 (max 9), also at src/report.ts:1-12

How to fix:
- cognitive complexity: flatten nested branching with early returns and extract nested blocks into named functions.
- nesting depth: replace nested conditions with guard clauses or move inner blocks into functions.
- duplicated lines: extract the repeated code into one shared function or module and call it from every location.
`);
  });

  it('exits 1 and lists the errors first when a value exceeds an error limit', () => {
    const result = runCheck(['--error', 'duplicateLines=12', '--error', 'functionNestingDepth=3']);
    expect(result.status).toBe(1);
    expect(result.stdout)
      .toContain(`Threshold violations: 3 errors, 0 warnings (1 functions, 0 files, 2 duplicated blocks) (4 files, 5 functions checked).
error: src/legacy.ts:1-21 decide: cognitive complexity 24 (warning max 15; largest parts L4-10 12, L16 2, L17 2), nesting depth 5 (max 3)
error: src/report.ts:1-12: duplicated lines 12 (max 11), also at src/summary.ts:1-12
error: src/summary.ts:1-12: duplicated lines 12 (max 11), also at src/report.ts:1-12
`);
    expect(runCheck(['--error', 'duplicateLines=12']).stdout)
      .toContain(`2 errors, 1 warnings (1 functions, 0 files, 2 duplicated blocks) (4 files, 5 functions checked).
error: src/report.ts:1-12: duplicated lines 12 (max 11), also at src/summary.ts:1-12
error: src/summary.ts:1-12: duplicated lines 12 (max 11), also at src/report.ts:1-12
warning: src/legacy.ts:1-21 decide:`);
  });

  it('reports a limit that a function and a function nested in it both exceed only for the outer one', () => {
    writeSource(
      'src/wrapped.ts',
      legacy.replace(
        /^export function decide\(([^)]*)\): number \{\n([\s\S]*?)\n\}\n/u,
        'export function wrapped($1): number {\n  return [0].map(() => {\n$2\n  })[0]!;\n}\n'
      )
    );
    const { stdout } = runCheck(['src/wrapped.ts']);
    // The callback holds all of the complexity, so the parts named are those inside it.
    expect(stdout).toContain(' wrapped: cognitive complexity 35 (max 30; largest parts L5-11 15, L17 3, L18 3)\n');
    // Nesting depth covers a function's own body only, so the nested function alone exceeds its limit.
    expect(stdout).toMatch(/ <anonymous>: nesting depth 5 \(max 4\)\n/u);
  });

  it('names the nested functions among the parts adding the most cognitive complexity', () => {
    writeSource(
      'src/factory.ts',
      `export function createCounter(limit: number): { step: () => number; reset: () => void } {
  let count = 0;
  const step = (): number => {
    for (let index = 0; index < limit; index++) {
      if (index % 2 === 0) count += 1;
    }
    return count;
  };
  const reset = (): void => {
    if (count > limit) {
      if (limit > 0) count = 0;
    }
  };
  if (limit < 0) count = limit;
  return { step, reset };
}
`
    );
    expect(runCheck(['src/factory.ts', '--warn', 'functionCognitiveComplexity=5']).stdout).toContain(
      ' createCounter: cognitive complexity 11 (max 5; largest parts L3-8 step 5, L9-13 reset 5, L14 1)\n'
    );
    // Two functions on one line are told apart.
    writeSource(
      'src/oneLine.ts',
      'export function pair(a: boolean, b: boolean): void { const first = () => { if (a) pair(b, a); }; const second = () => { if (b) pair(a, b); }; first(); second(); }\n'
    );
    expect(runCheck(['src/oneLine.ts', '--warn', 'functionCognitiveComplexity=3']).stdout).toContain(
      'largest parts L1 first 2, L1 second 2)'
    );
    // Also when a wrapper around one of them is replaced by what it holds.
    writeSource(
      'src/oneLineWrapped.ts',
      'export function wrappedPair(xs: number[], a: boolean, b: boolean): number { for (const it of xs) { const first = () => { if (a) { wrappedPair([it], b, a); } }; } const second = () => { const both = a && b; if (both) { wrappedPair(xs, b, a); } }; return 0; }\n'
    );
    expect(runCheck(['src/oneLineWrapped.ts', '--warn', 'functionCognitiveComplexity=2']).stdout).toContain(
      'largest parts L1 first 3, L1 second 3)'
    );
  });

  it('keeps a named nested function holding most of the complexity as the part to act on', () => {
    writeSource(
      'src/holderFactory.ts',
      `export function createHolder(limit: number): unknown {
  const holder = {
    [\`st
ep\`](value: number): number {
      for (let index = 0; index < limit; index++) {
        if (index % 2 === 0) {
          if (value > index) return index;
        }
      }
      return value;
    },
  };
  return holder;
}
`
    );
    expect(runCheck(['src/holderFactory.ts', '--warn', 'functionCognitiveComplexity=5']).stdout).toContain(
      ' createHolder: cognitive complexity 9 (max 5; largest parts L3-11 [`st ep`] 9)\n'
    );
  });

  it('leaves a member of an anonymous class unqualified', () => {
    writeSource(
      'src/Outer.java',
      'class Outer {\n  Runnable r = new Runnable() {\n    public void run(int a, int b, int c, int d, int e, int f, int g) {}\n  };\n}\n'
    );
    expect(runCheck(['src/Outer.java']).stdout).toContain('src/Outer.java:3-3 run: parameters 7 (max 6)\n');
  });

  it('names a C++ method defined outside its class with the scope it names', () => {
    writeSource(
      'src/rules.cpp',
      'class Rules {}; namespace ns { class Rules {}; }\nint ns::Rules::decide(int a, int b, int c, int d, int e, int f, int g) { return a; }\nint& Rules::ref(int& a, int b, int c, int d, int e, int f, int g) { return a; }\nRules::operator std::string() { if (flag) return {}; return {}; }\nnamespace ns { int inside(int a, int b, int c, int d, int e, int f, int g) { return a; } int Rules::other(int a, int b, int c, int d, int e, int f, int g) { return a; } }\nnamespace ns { int ns::Rules::spelled(int a, int b, int c, int d, int e, int f, int g) { return a; } }\nnamespace ns { namespace { int local(int a, int b, int c, int d, int e, int f, int g) { return a; } } }\n'
    );
    const { stdout } = runCheck(['src/rules.cpp']);
    expect(stdout).toContain('src/rules.cpp:2-2 ns::Rules.decide: parameters 7 (max 6)\n');
    expect(stdout).toContain('src/rules.cpp:3-3 Rules.ref: parameters 7 (max 6)\n');
    expect(stdout).toContain('src/rules.cpp:5-5 ns.inside: parameters 7 (max 6)\n');
    // An unnamed namespace adds nothing to the name.
    expect(stdout).toContain('src/rules.cpp:7-7 ns.local: parameters 7 (max 6)\n');
    // A friend belongs to the namespace around its class, however nested the class,
    // `namespace a::b` names two scopes, and template arguments add nothing.
    writeSource(
      'src/more.cpp',
      'namespace a :: b { struct Outer { class Rules { friend int near(int a, int b, int c, int d, int e, int f, int g) { return a; } }; }; }\ntemplate <typename T> int a::b::Plain<T>::spelled(int a, int b, int c, int d, int e, int f, int g) { return a; }\nnamespace values { auto bound = [](int a, int b, int c, int d, int e, int f, int g) { return a; }; }\nstruct Holder { union Inner { void member(int a, int b, int c, int d, int e, int f, int g) {} }; };\nnamespace ns { template <> class ns::Box<int> { void put(int a, int b, int c, int d, int e, int f, int g) {} }; }\nnamespace gauge { struct gauge { void same(int a, int b, int c, int d, int e, int f, int g) {} }; }\nnamespace lib { inline namespace v2 { struct Thing { void in(int a, int b, int c, int d, int e, int f, int g) {} }; } }\nvoid lib::v2::Thing::out(int a, int b, int c, int d, int e, int f, int g) {}\nvoid app::v2::Plain::keep(int a, int b, int c, int d, int e, int f, int g) {}\nnamespace lib { struct v2::Thing { void member(int a, int b, int c, int d, int e, int f, int g) {} }; }\nnamespace mod::inline /* since 3 */ v3 { struct Part { void nested(int a, int b, int c, int d, int e, int f, int g) {} }; }\n'
    );
    const more = runCheck(['src/more.cpp']).stdout;
    expect(more).toContain('src/more.cpp:1-1 a::b.near: parameters 7 (max 6)\n');
    expect(more).toContain('src/more.cpp:2-2 a::b::Plain.spelled: parameters 7 (max 6)\n');
    // A lambda is a member of the namespace declaring the variable it is bound to.
    expect(more).toContain('src/more.cpp:3-3 values.bound: parameters 7 (max 6)\n');
    expect(more).toContain('src/more.cpp:5-5 ns::Box.put: parameters 7 (max 6)\n');
    // An inline namespace adds nothing, as a definition outside it spells none.
    expect(more).toContain('src/more.cpp:7-7 lib::Thing.in: parameters 7 (max 6)\n');
    expect(more).toContain('src/more.cpp:8-8 lib::Thing.out: parameters 7 (max 6)\n');
    expect(more).toContain('src/more.cpp:10-10 lib::Thing.member: parameters 7 (max 6)\n');
    expect(more).toContain('src/more.cpp:11-11 mod::Part.nested: parameters 7 (max 6)\n');
    // A plain namespace of the same name elsewhere stays.
    expect(more).toContain('src/more.cpp:9-9 app::v2::Plain.keep: parameters 7 (max 6)\n');
    // A class named like its namespace keeps both names.
    expect(more).toContain('src/more.cpp:6-6 gauge::gauge.same: parameters 7 (max 6)\n');
    // A union is a class like a struct.
    expect(more).toContain('src/more.cpp:4-4 Holder::Inner.member: parameters 7 (max 6)\n');
    // A namespace both enclosing and spelled out is counted once.
    expect(stdout).toContain('src/rules.cpp:6-6 ns::Rules.spelled: parameters 7 (max 6)\n');
    // The same method is named alike whether it is defined inside its namespace or outside.
    expect(stdout).toContain('src/rules.cpp:5-5 ns::Rules.other: parameters 7 (max 6)\n');
    // The `::` of the conversion type belongs to the name, not to the scope.
    expect(runCheck(['src/rules.cpp', '--warn', 'functionCognitiveComplexity=0']).stdout).toContain(
      'src/rules.cpp:4-4 Rules.operator std::string: cognitive complexity 1 (max 0; largest parts L4 1)\n'
    );
  });

  it('names a function written as the value of a field with the class declaring the field', () => {
    writeSource(
      'src/Values.java',
      'class Values {\n  Seven member = (a, b, c, d, e, f, g) -> a;\n  int method(int a, int b, int c, int d, int e, int f, int g) { return a; }\n}\ninterface Seven { int apply(int a, int b, int c, int d, int e, int f, int g); }\n'
    );
    const { stdout } = runCheck(['src/Values.java']);
    expect(stdout).toContain('src/Values.java:2-2 Values.member: parameters 7 (max 6)\n');
    expect(stdout).toContain('src/Values.java:3-3 Values.method: parameters 7 (max 6)\n');
  });

  it('names a method of an object literal with the path the object is bound to', () => {
    writeSource(
      'src/outer.ts',
      'export class Outer {\n  value = {\n    run(a: number, b: number, c: number, d: number, e: number, f: number, g: number) {\n      return a;\n    },\n  };\n}\n'
    );
    expect(runCheck(['src/outer.ts']).stdout).toContain('src/outer.ts:3-5 Outer.value.run: parameters 7 (max 6)\n');
  });

  it('names a Ruby singleton method with the object it is defined on', () => {
    writeSource(
      'src/rules.rb',
      'class Rules\n  class << Other\n    def decide(a, b, c, d, e, f, g)\n    end\n  end\n\n  def self.build(a, b, c, d, e, f, g)\n  end\n\n  private def hidden(a, b, c, d, e, f, g)\n  end\nend\n'
    );
    const { stdout } = runCheck(['src/rules.rb']);
    expect(stdout).toContain(' Other.decide: parameters 7 (max 6)\n');
    expect(stdout).toContain(' Rules.build: parameters 7 (max 6)\n');
    // A definition passed to `private` is still a member.
    expect(stdout).toContain(' Rules.hidden: parameters 7 (max 6)\n');
  });

  it('names a member of a Kotlin companion with the class it accompanies', () => {
    writeSource(
      'src/Companion.kt',
      'class Companion {\n  companion object {\n    fun build(a: Int, b: Int, c: Int, d: Int, e: Int, f: Int, g: Int): Int { return a }\n  }\n}\n'
    );
    expect(runCheck(['src/Companion.kt']).stdout).toContain(
      'src/Companion.kt:3-3 Companion.build: parameters 7 (max 6)\n'
    );
  });

  it('names a Go method with its receiver type', () => {
    writeSource(
      'src/rules.go',
      'package rules\n\nfunc (r *Rules) Decide(a, b, c, d, e, f, g int) int {\n\treturn a\n}\n'
    );
    expect(runCheck(['src/rules.go']).stdout).toContain('src/rules.go:3-5 Rules.Decide: parameters 7 (max 6)\n');
  });

  it('prints a single line and exits 0 when nothing exceeds a threshold', () => {
    const result = runCheck(['src/calc.ts']);
    expect(result.status).toBe(0);
    expect(result.stdout).toBe('No threshold violations: 1 files, 1 functions checked.\n');
  });

  it('lists at most three partner locations of a duplicated block', () => {
    writeSource('src/copies/a.ts', reportFunction('copyA'));
    expect(runCheck(['src/copies']).stdout).toContain(
      'src/copies/a.ts:1-12: duplicated lines 12 (max 9), also at src/report.ts:1-12, src/summary.ts:1-12\n'
    );
    // A fractional limit allows the whole line counts below it.
    expect(runCheck(['src/copies', '--warn', 'duplicateLines=11.5']).stdout).toContain('duplicated lines 12 (max 11)');
    writeSource('src/copies/b.ts', reportFunction('copyB'));
    writeSource('src/copies/c.ts', reportFunction('copyC'));
    expect(runCheck(['src/copies']).stdout).toContain(
      'src/copies/a.ts:1-12: duplicated lines 12 (max 9), also at src/copies/b.ts:1-12, src/copies/c.ts:1-12, src/report.ts:1-12, ...\n'
    );
  });

  it('measures a duplicated block by its code lines, whatever comments and blank lines it holds', () => {
    const commented = reportFunction('commented').replaceAll(/^ {2}const /gmu, '\n  // A step.\n  const ');
    writeSource('src/commented.ts', commented);
    expect(runCheck(['src/commented.ts']).stdout).toContain(
      'src/commented.ts:1-22: duplicated lines 12 (max 9), also at src/report.ts:1-12'
    );
    expect(runCheck(['src/commented.ts', '--warn', 'duplicateLines=13']).stdout).not.toContain('duplicated');
  });

  it('detects duplication against the git-visible files of the whole repository, with or without --base', () => {
    writeSource('.gitignore', 'build/\n');
    writeSource('build/generated.ts', otherFunction('generated'));
    writeSource('src2/fresh.ts', otherFunction('fresh'));
    // The only other copy is git-ignored, so neither mode sees duplication.
    expect(hasViolations(['src2'])).toBe(false);
    expect(hasViolations(['--base', 'main', 'src2'])).toBe(false);

    writeSource('lib/origin.ts', otherFunction('origin'));
    // A copy outside the target is a partner in both modes, under its repository-relative path.
    const line = 'src2/fresh.ts:1-13: duplicated lines 13 (max 9), also at lib/origin.ts:1-13\n';
    expect(runCheck(['src2']).stdout).toContain(line);
    expect(runCheck(['--base', 'main', 'src2']).stdout).toContain(line);
    expect(runCheck(['src2']).stdout).toContain('(1 files, 2 functions checked)');
  });

  it('ranks a copy outside the target by its size like one inside', () => {
    // A copy of the statements only, which comments stretch over more lines than a full copy.
    const statements = reportFunction('partial').split('\n').slice(1, 10).join('\n  // A step.\n\n');
    writeSource(
      'src/padded.ts',
      `export function digest(items: number[], label: string): string {\n  console.log(label);\n${statements}\n  return \`\${label}: \${weighted}\`;\n}\n`
    );
    writeSource('src/sub/full.ts', reportFunction('full'));
    expect(runCheck(['src/sub', '--warn', 'duplicateLines=5']).stdout).toContain(
      'src/sub/full.ts:1-12: duplicated lines 12 (max 4), also at src/report.ts:1-12, src/summary.ts:1-12, src/padded.ts:1-29\n'
    );
  });

  it('prints a JSON report with --json', () => {
    const result = runCheck(['--json']);
    expect(result.status).toBe(0);
    expect(JSON.parse(result.stdout)).toEqual({
      passed: true,
      summary: {
        violationCount: 3,
        errorViolationCount: 0,
        warningViolationCount: 3,
        functionViolationCount: 1,
        fileViolationCount: 0,
        duplicationViolationCount: 2,
        projectViolationCount: 0,
        checkedFileCount: 4,
        checkedFunctionCount: 5,
        allowedLimitCount: 0,
      },
      violations: [
        {
          kind: 'function',
          level: 'warning',
          file: 'src/legacy.ts',
          startLine: 1,
          endLine: 21,
          name: 'decide',
          exceeded: [
            {
              metric: 'functionCognitiveComplexity',
              label: 'cognitive complexity',
              value: 24,
              level: 'warning',
              limit: 15,
            },
            { metric: 'functionNestingDepth', label: 'nesting depth', value: 5, level: 'warning', limit: 4 },
          ],
          largestBlocks: [
            { startLine: 4, endLine: 10, cognitiveComplexity: 12 },
            { startLine: 16, endLine: 16, cognitiveComplexity: 2 },
            { startLine: 17, endLine: 17, cognitiveComplexity: 2 },
          ],
        },
        {
          kind: 'duplication',
          level: 'warning',
          file: 'src/report.ts',
          startLine: 1,
          endLine: 12,
          exceeded: [{ metric: 'duplicateLines', label: 'duplicated lines', value: 12, level: 'warning', limit: 10 }],
          partners: [{ file: 'src/summary.ts', startLine: 1, endLine: 12 }],
        },
        {
          kind: 'duplication',
          level: 'warning',
          file: 'src/summary.ts',
          startLine: 1,
          endLine: 12,
          exceeded: [{ metric: 'duplicateLines', label: 'duplicated lines', value: 12, level: 'warning', limit: 10 }],
          partners: [{ file: 'src/report.ts', startLine: 1, endLine: 12 }],
        },
      ],
      directiveProblems: [],
      errors: [],
      warnings: [],
    });
  });

  it('reports a file-level violation with the file as its span', () => {
    const result = runCheck(['--json', '--warn', 'fileNcss=4', 'src/calc.ts']);
    expect((JSON.parse(result.stdout) as { violations: unknown[] }).violations).toEqual([
      {
        kind: 'file',
        level: 'warning',
        file: 'src/calc.ts',
        startLine: 1,
        endLine: 7,
        exceeded: [{ metric: 'fileNcss', label: 'file NCSS', value: 5, level: 'warning', limit: 4 }],
      },
    ]);
    expect(runCheck(['--warn', 'fileNcss=4', 'src/calc.ts']).stdout).toContain(
      '\nwarning: src/calc.ts: file NCSS 5 (max 4)\n'
    );
  });
});

describe('code-gauge check: thresholds', () => {
  it('applies the config file over the defaults and the command line over the config file', () => {
    expect(hasViolations(['src/calc.ts'])).toBe(false);
    writeConfig({ rules: { functionNcss: { warn: 3 } } });
    expect(runCheck(['src/calc.ts']).stdout).toContain('calc.ts:1-7 total: NCSS 5 (max 3)\n');
    expect(hasViolations(['src/calc.ts', '--warn', 'functionNcss=5'])).toBe(false);
    expect(runCheck(['src/calc.ts', '--warn', 'functionNcss=4']).stdout).toContain('NCSS 5 (max 4)');
  });

  it('disables a rule or one of its levels with "off" in the config file or on the command line', () => {
    writeConfig({
      rules: {
        functionNestingDepth: { warn: 4 },
        functionCognitiveComplexity: { warn: 'off' },
        duplicateLines: 'off',
      },
    });
    const result = runCheck([]);
    expect(result.stdout).toContain('1 warnings (1 functions, 0 files, 0 duplicated blocks)');
    expect(result.stdout).toContain('src/legacy.ts:1-21 decide: nesting depth 5 (max 4)\n');
    expect(hasViolations(['--warn', 'functionNestingDepth=off'])).toBe(false);
  });

  it('overrides rules for the files matching glob patterns, each later entry changing only the levels it sets', () => {
    writeSource(
      'src/calc.py',
      'def total(items):\n    result = 0\n    for item in items:\n        result += item\n    return result\n'
    );
    writeConfig({
      rules: {
        functionNcss: { warn: 3 },
        duplicateLines: 'off',
        functionCognitiveComplexity: 'off',
        functionNestingDepth: 'off',
      },
      overrides: [
        { files: ['**/*.ts'], rules: { functionNcss: { warn: 2, error: 4 } } },
        // A later entry changes only the level it sets: the error limit of 4 stays.
        { files: ['src/*.ts'], rules: { functionNcss: { warn: 'off' } } },
        { files: ['**/*.py'], rules: { functionNcss: 'off' } },
      ],
    });
    const result = runCheck([]);
    expect(result.status).toBe(1);
    expect(result.stdout).toContain('error: src/calc.ts:1-7 total: NCSS 5 (max 4)\n');
    expect(result.stdout).not.toContain('calc.py');
    // With the error level off, the later entry's warn "off" leaves nothing to report.
    expect(hasViolations(['--error', 'functionNcss=off'])).toBe(false);
    // The command line wins over the overrides too.
    expect(runCheck(['--warn', 'functionNcss=3']).stdout).toContain('src/calc.py:1-5 total: NCSS 5 (max 3)\n');
  });

  it('keeps 0 as a limit', () => {
    writeConfig({ rules: { functionNcss: { warn: 0 } } });
    expect(runCheck(['src/calc.ts']).stdout).toContain('NCSS 5 (max 0)');
  });

  it.each([
    [
      'the replaced thresholds section',
      { thresholds: { error: { maxFunctionNcss: 1 } } },
      '"thresholds" is no longer supported; use "rules" (and "overrides" for file patterns).',
    ],
    ['an unknown metric', { rules: { maxFunctionNcss: { warn: 1 } } }, 'unknown setting "maxFunctionNcss" in "rules"'],
    [
      'an unknown level',
      { rules: { functionNcss: { warning: 1 } } },
      'unknown setting "warning" in "rules.functionNcss"',
    ],
    [
      'a null limit',
      // oxlint-disable-next-line unicorn/no-null -- JSON null is the value under test.
      { rules: { functionNcss: { warn: null } } },
      '"rules.functionNcss.warn" must be a non-negative number or "off"',
    ],
    ['a false rule', { rules: { functionNcss: false } }, '"rules.functionNcss" must be "off" or an object'],
    [
      'a negative limit',
      { rules: { fileNcss: { error: -1 } } },
      '"rules.fileNcss.error" must be a non-negative number or "off"',
    ],
    [
      'the test share inside an override',
      { overrides: [{ files: ['**'], rules: { testNcssPercent: 'off' } }] },
      'unknown setting "testNcssPercent" in "overrides.0.rules"',
    ],
  ])('rejects %s in the config file', (_, config, message) => {
    writeConfig(config);
    const result = runCheck([]);
    expect(result.status).toBe(2);
    expect(result.stderr).toContain(message);
  });

  it('rejects a threshold option that is neither a number nor "off"', () => {
    const result = runCheck(['--warn', 'functionNcss=none']);
    expect(result.status).toBe(2);
    expect(result.stderr).toContain('Expected the limit to be a non-negative number or "off".');
  });

  it('points a per-threshold option of earlier releases to its replacement', () => {
    const result = runCheck(['--warning-max-function-ncss', '3']);
    expect(result.status).toBe(2);
    expect(result.stderr).toContain('use --warn <metric=limit> or --error <metric=limit>');
  });
});

describe('code-gauge check: allow directives', () => {
  it('allows the warnings of the function a directive precedes', () => {
    writeSource('src/legacy.ts', allowDecide());
    expect(runCheck(['src/legacy.ts']).stdout).toBe(
      'No threshold violations: 1 files, 2 functions checked, 2 exceeded limits allowed by directives.\n'
    );
  });

  it('never allows an error, reporting it only once', () => {
    writeSource('src/legacy.ts', allowDecide());
    const result = runCheck(['src/legacy.ts', '--error', 'functionCognitiveComplexity=20']);
    expect(result.status).toBe(1);
    expect(result.stdout)
      .toBe(`Threshold violations: 1 errors, 0 warnings (1 functions, 0 files, 0 duplicated blocks) (1 files, 2 functions checked, 1 exceeded limits allowed by directives).
error: src/legacy.ts:3-23 decide: cognitive complexity 24 (max 20; largest parts L6-12 12, L18 2, L19 2)

How to fix:
- cognitive complexity: flatten nested branching with early returns and extract nested blocks into named functions.
`);
  });

  it('covers the functions nested in the function a directive precedes', () => {
    writeSource(
      'src/nested.ts',
      `// code-gauge-allow functionParameterCount -- the handlers take the protocol's fields\nexport function outer(a, b, c, d, e, f, g) {\n  return (h, i, j, k, l, m, n, o) => a + h;\n}\n`
    );
    expect(runCheck(['src/nested.ts']).stdout).toBe(
      'No threshold violations: 1 files, 2 functions checked, 2 exceeded limits allowed by directives.\n'
    );
  });

  it('keeps a directive on a nested function whose limit the enclosing function reports', () => {
    writeSource(
      'src/nested.ts',
      `export function outer(x: number) {\n  // code-gauge-allow functionNcss -- the steps stay together\n  function inner() {\n    const a = 1;\n    const b = 2;\n    return a + b;\n  }\n  return inner() + x;\n}\n`
    );
    const result = runCheck(['src/nested.ts', '--warn', 'functionNcss=2']);
    expect(result.status).toBe(0);
    expect(result.stdout).toContain('warning: src/nested.ts:1-9 outer: NCSS 6 (max 2)\n');
    expect(result.stdout).not.toContain('code-gauge-allow');
  });

  it('attaches a directive only to a function starting on the next code line', () => {
    writeSource(
      'src/wide.py',
      `# code-gauge-allow functionParameterCount -- registered handlers\n@registered(\n    name="empty",\n)\nclass Empty:\n    pass\n\n\ndef later(a, b, c, d, e, f, g, h):\n    return a\n`
    );
    const { stdout } = runCheck(['src/wide.py']);
    expect(stdout).toContain(
      "error: src/wide.py:1: no function starts on line 2, the code after code-gauge-allow; put it right above the line a function starts on (below decorators the function's span leaves out), or use code-gauge-allow-file\nwarning: src/wide.py:9-10 later: parameters 8 (max 6)\n"
    );

    writeSource(
      'src/calc.ts',
      `// code-gauge-allow functionParameterCount -- followed by a blank line\n\nexport function wide(a, b, c, d, e, f, g, h) {\n  return a;\n}\n`
    );
    expect(runCheck(['src/calc.ts']).stdout).toContain(
      'error: src/calc.ts:1: code-gauge-allow must directly precede a function; use code-gauge-allow-file for the whole file\n'
    );
  });

  it('allows the duplicated blocks starting in the function it precedes, each copy on its own', () => {
    writeSource(
      'src/report.ts',
      `/** Sums the report. */\n// code-gauge-allow duplicateLines -- the summary may diverge soon\n${reportFunction('reportTotal')}`
    );
    expect(runCheck([]).stdout).toContain(`
warning: src/legacy.ts:1-21 decide: cognitive complexity 24 (max 15; largest parts L4-10 12, L16 2, L17 2), nesting depth 5 (max 4)
warning: src/summary.ts:1-12: duplicated lines 12 (max 9), also at src/report.ts:3-14
`);
  });

  it('allows the warnings of every function and block of the file with code-gauge-allow-file', () => {
    writeSource(
      'src/wide.py',
      `"""Benchmark helpers."""\n# code-gauge-allow-file functionParameterCount -- each benchmark passes its whole setup\n\n@measure\ndef run(a, b, c, d, e, f, g, h):\n    return a\n\n\ndef rest(a, b, c, d, e, f, g):\n    return a\n`
    );
    expect(runCheck(['src/wide.py']).stdout).toBe(
      'No threshold violations: 1 files, 2 functions checked, 2 exceeded limits allowed by directives.\n'
    );
  });

  it('applies a directive below the decorators a function span leaves out', () => {
    writeSource(
      'src/wide.py',
      `@route("/search(")\n# code-gauge-allow functionParameterCount -- the route passes every query parameter\ndef search(a, b, c, d, e, f, g, h):\n    return a\n`
    );
    expect(runCheck(['src/wide.py']).stdout).toBe(
      'No threshold violations: 1 files, 1 functions checked, 1 exceeded limits allowed by directives.\n'
    );
  });

  it('fails on directives it cannot apply and those allowing nothing', () => {
    writeSource(
      'src/calc.ts',
      `// code-gauge-allow functionNcss
${calc}
// code-gauge-allow functionNcss 20 -- with a max
// code-gauge-allow functionNcss -- unused
${calc.replace('total', 'sum')}
// code-gauge-allow fileNcss -- a file metric
// code-gauge-allow functionLength -- unknown
export const offset = '// code-gauge-allow functionNcss -- in a string';

// code-gauge-allow functionNcss -- followed by a blank line

export const scale = 2;
`
    );
    const result = runCheck(['src/calc.ts', '--json']);
    expect(result.status).toBe(1);
    const malformed = 'malformed directive; expected `code-gauge-allow <metric> -- <reason>` with a reason';
    const report = JSON.parse(result.stdout) as { passed: boolean; directiveProblems: unknown };
    expect(report.passed).toBe(false);
    expect(report.directiveProblems).toEqual([
      { file: 'src/calc.ts', line: 1, message: malformed },
      { file: 'src/calc.ts', line: 10, message: malformed },
      {
        file: 'src/calc.ts',
        line: 11,
        message: 'code-gauge-allow functionNcss: no functionNcss limit is exceeded; remove the directive',
      },
      { file: 'src/calc.ts', line: 20, message: 'fileNcss is measured per file; allow it with code-gauge-allow-file' },
      {
        file: 'src/calc.ts',
        line: 21,
        message: expect.stringMatching(
          /^unknown metric functionLength; expected one of functionCognitiveComplexity, /u
        ),
      },
      {
        file: 'src/calc.ts',
        line: 24,
        message: 'code-gauge-allow must directly precede a function; use code-gauge-allow-file for the whole file',
      },
    ]);
  });

  it('with --base, keeps allowing a touched function and reports a directive only where the change touches it', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource(
      'src/legacy.ts',
      `${allowDecide()}\n// code-gauge-allow functionNcss -- unused\nexport function spare(): number {\n  return 0;\n}\n`
    );
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'allow']);

    writeSource('src/legacy.ts', readSource('src/legacy.ts').replace('return fallback;', 'return fallback + 0;'));
    expect(runCheck(['--base', 'HEAD']).stdout).toMatch(
      /^No threshold violations: 1 changed files, 1 functions checked, 2 exceeded limits allowed by directives; base HEAD, merge-base [0-9a-f]{12}\.\n$/u
    );

    writeSource('src/legacy.ts', readSource('src/legacy.ts').replace('return 0;', 'return 1;'));
    expect(runCheck(['--base', 'HEAD']).stdout).toContain(
      'error: src/legacy.ts:30: code-gauge-allow functionNcss: no functionNcss limit is exceeded; remove the directive\n'
    );
  });

  it.each([
    ['removing', ''],
    ['changing the metric of', '// code-gauge-allow functionNcss -- each branch is a documented rule\n'],
  ])('with --base, reports the function after %s its directive', (_, replacement) => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource('src/legacy.ts', `export const offset = 1;\n\n${allowDecide()}`);
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'allow']);

    writeSource(
      'src/legacy.ts',
      readSource('src/legacy.ts').replace(
        '// code-gauge-allow functionCognitiveComplexity -- each branch is a documented rule\n',
        replacement
      )
    );
    expect(runCheck(['--base', 'HEAD']).stdout).toMatch(
      /\nwarning: src\/legacy\.ts:\d+-\d+ decide: cognitive complexity 24 /u
    );
  });

  it.each([
    [
      'removing a code-gauge-allow-file line',
      (source: string) => source.replace(/^# code-gauge-allow-file .*\n/mu, ''),
      'warning: src/wide.py:3-4 first: parameters 8 (max 6)\n',
    ],
    [
      'inserting a blank line below a directive',
      (source: string) => source.replace('handlers\n', 'handlers\n\n'),
      'error: src/wide.py:9: code-gauge-allow must directly precede a function; use code-gauge-allow-file for the whole file\n',
    ],
  ])('with --base, checks the whole file after %s', (_, edit, expected) => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource(
      'src/wide.py',
      `# code-gauge-allow-file functionParameterCount -- each benchmark passes its whole setup\n\n\ndef first(a, b, c, d, e, f, g, h):\n    return a\n\n\n@registered\n# code-gauge-allow functionParameterCount -- registered handlers\ndef empty(a, b, c, d, e, f, g, h):\n    return a\n`
    );
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'allow']);

    writeSource('src/wide.py', edit(readSource('src/wide.py')));
    expect(runCheck(['--base', 'HEAD']).stdout).toContain(expected);
  });

  it('with --base, checks only the function when a change edits its first line below a directive', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource(
      'src/calc.ts',
      `export function other(a, b, c, d, e, f, g, h) {\n  return a;\n}\n\n// code-gauge-allow functionParameterCount -- vendor api\nexport function create(a, b, c, d, e, f, g, h) {\n  return a;\n}\n`
    );
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'allow']);

    writeSource(
      'src/calc.ts',
      readSource('src/calc.ts').replace('create(a, b, c, d, e, f, g, h)', 'create(a, b, c, d, e, f, g, hh)')
    );
    expect(runCheck(['--base', 'HEAD']).stdout).toMatch(
      /^No threshold violations: 1 changed files, 1 functions checked, 1 exceeded limits allowed by directives;/u
    );
  });

  it('with --base, checks the whole file after deleting a blank line below a Python directive', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource(
      'src/wide.py',
      'def other(a, b, c, d, e, f, g, h):\n    return a\n\n\n# code-gauge-allow functionNcss -- registered handlers\n\ndef wide(a):\n    return a\n'
    );
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'allow']);

    writeSource('src/wide.py', readSource('src/wide.py').replace('handlers\n\n', 'handlers\n'));
    // `other` lies outside the change, so only checking the whole file reports it.
    expect(runCheck(['--base', 'HEAD']).stdout).toContain(
      'error: src/wide.py:5: code-gauge-allow functionNcss: no functionNcss limit is exceeded; remove the directive\nwarning: src/wide.py:1-2 other: parameters 8 (max 6)\n'
    );
  });

  it.each([
    [
      'its last statement',
      'def job():\n    send()\n    record()\n    archive()\n',
      'def job():\n    send()\n    record()\n',
    ],
    [
      'statements below a surviving comment',
      'def job():\n    send()\n    record()\n    # archive\n    archive()\n    clean()\n',
      'def job():\n    send()\n    record()\n    # archive\n',
    ],
  ])('with --base, reports a directive unneeded after deleting %s of its Python function', (_, before, after) => {
    runGit(['checkout', '-q', '-b', 'feature']);
    const directive = '# code-gauge-allow functionNcss -- keep the job steps together\n';
    writeSource('src/job.py', `${directive}${before}`);
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'job']);

    writeSource('src/job.py', `${directive}${after}`);
    const result = runCheck(['--base', 'HEAD', '--warn', 'functionNcss=3']);
    expect(result.status).toBe(1);
    expect(result.stdout).toMatch(/^Directive errors: 1 \(1 changed files, /u);
    expect(result.stdout).toContain(
      'error: src/job.py:1: code-gauge-allow functionNcss: no functionNcss limit is exceeded; remove the directive\n'
    );
  });

  it('with --base, reports the function after removing its directive from a CRLF file', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    runGit(['config', 'core.autocrlf', 'false']);
    writeSource(
      'src/calc.ts',
      '// code-gauge-allow functionParameterCount -- vendor api\r\nexport function wide(a, b, c, d, e, f, g, h) {\r\n  return a;\r\n}\r\n'
    );
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'allow']);

    writeSource('src/calc.ts', readSource('src/calc.ts').split('\r\n').slice(1).join('\r\n'));
    expect(runCheck(['--base', 'HEAD']).stdout).toContain('warning: src/calc.ts:1-3 wide: parameters 8 (max 6)\n');
  });

  it('with --base, does not check the whole file for a deletion right below code-gauge-allow-file', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource(
      'src/calc.ts',
      `// code-gauge-allow-file functionParameterCount -- generated-like tables\nimport { a } from './a';\n\nexport function wide(a, b, c, d, e, f, g, h) {\n  return a;\n}\n`
    );
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'allow']);

    writeSource('src/calc.ts', readSource('src/calc.ts').replace("import { a } from './a';\n", ''));
    expect(runCheck(['--base', 'HEAD']).stdout).toMatch(
      /^No threshold violations: 1 changed files, 0 functions checked/u
    );
  });

  it('with --base, does not take a deleted line of a multi-line string for a directive', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource(
      'src/calc.ts',
      'export function wide(a, b, c, d, e, f, g, h) {\n  return a;\n}\n\nexport const usage = `\n// code-gauge-allow functionNcss -- an example\n`;\n'
    );
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'usage']);

    writeSource('src/calc.ts', readSource('src/calc.ts').replace('an example', 'the example'));
    expect(runCheck(['--base', 'HEAD']).stdout).toMatch(
      /^No threshold violations: 1 changed files, 0 functions checked/u
    );
  });

  it('with --base, does not check a function for a deletion above it or of text mentioning a directive', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource(
      'src/wide.py',
      'def first(a):\n    x = a\n    print(x)\n    return x\n\n\ndef wide(a, b, c, d, e, f, g, h):\n    return a\n'
    );
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'wide']);

    writeSource('src/wide.py', readSource('src/wide.py').replace('    return x\n', ''));
    expect(runCheck(['--base', 'HEAD']).stdout).toMatch(
      /^No threshold violations: 1 changed files, 1 functions checked/u
    );

    writeSource(
      'src/wide.py',
      readSource('src/wide.py').replace('print(x)', 'print("// code-gauge-allow is documented")')
    );
    runGit(['commit', '-q', '-am', 'hint']);
    writeSource(
      'src/wide.py',
      readSource('src/wide.py').replace('// code-gauge-allow is documented', 'see the README')
    );
    expect(runCheck(['--base', 'HEAD']).stdout).toMatch(
      /^No threshold violations: 1 changed files, 1 functions checked/u
    );
  });
});

describe('code-gauge check --base', () => {
  it('passes an unchanged working tree despite the violations it already holds', () => {
    const result = runCheck(['--base', 'main']);
    expect(result.status).toBe(0);
    expect(result.stdout).toMatch(
      /^No threshold violations: 0 changed files, 0 functions checked; base main, merge-base [0-9a-f]{12}\.\n$/u
    );
  });

  it('reports a violating function only when the change touches its span', () => {
    writeSource('src/legacy.ts', legacy.replace('const same = value;', 'const same = value + 0;'));
    expect(runCheck(['--base', 'main']).stdout).toMatch(
      /^No threshold violations: 1 changed files, 1 functions checked/u
    );

    writeSource('src/legacy.ts', legacy.replace('return fallback;', 'return fallback + 0;'));
    expect(runCheck(['--base', 'main']).stdout).toContain(
      'src/legacy.ts:1-21 decide: cognitive complexity 24 (max 15; largest parts L4-10 12, L16 2, L17 2), nesting depth 5 (max 4)\n'
    );
  });

  it('counts a pure deletion inside a function as touching it, but not one right after it', () => {
    writeSource('src/legacy.ts', legacy.replace('  if (d > 1) { return 4; }\n', ''));
    expect(runCheck(['--base', 'main']).stdout).toContain('src/legacy.ts:1-20 decide:');

    writeSource('src/legacy.ts', legacy.replace('}\n\nexport function identity', '}\nexport function identity'));
    expect(hasViolations(['--base', 'main'])).toBe(false);
  });

  it.each([
    ['right after the remaining statements', ''],
    ['after a blank line', '\n'],
    ['after a comment-only line', '# finish\n'],
  ])('counts deleting the last statement of a Python function %s as touching it', (_, gap) => {
    const wide = `def calculate(a, b, c, d, e, f, g, h):\n    print(a)\n${gap}    return a\n`;
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource('src/wide.py', wide);
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'wide']);
    writeSource('src/wide.py', wide.replace('    return a\n', ''));
    const result = runCheck(['--base', 'HEAD']);
    expect(result.stdout).toContain('src/wide.py:1-2 calculate: parameters 8 (max 6)\n');
  });

  it('keeps a function whose name spans lines on one line', () => {
    writeSource(
      'src/holder.ts',
      'export class Holder {\n  [`foo\nbar`](a, b, c, d, e, f, g, h) {\n    return a;\n  }\n}\n'
    );
    expect(runCheck(['src/holder.ts']).stdout).toContain(
      'src/holder.ts:2-5 Holder.[`foo bar`]: parameters 8 (max 6)\n'
    );
  });

  it('reports a file-level violation only for a changed file', () => {
    writeSource('src/calc.ts', `${calc}export const offset = 1;\n`);
    const result = runCheck(['--base', 'main', '--warn', 'fileNcss=5', '--json']);
    const report = JSON.parse(result.stdout) as { base: string; mergeBase: string; violations: { file: string }[] };
    expect(report.violations.map(({ file }) => file)).toEqual(['src/calc.ts']);
    expect(report.base).toBe('main');
    expect(report.mergeBase).toMatch(/^[0-9a-f]{40}$/u);
  });

  it('reports no file-level violation for a file whose lines did not change', () => {
    chmodSync(path.join(repoDir, 'src', 'calc.ts'), 0o755);
    expect(runCheck(['--base', 'main', '--warn', 'fileNcss=1']).stdout).toMatch(
      /^No threshold violations: 1 changed files, 0 functions checked/u
    );
  });

  it('reports the duplicated block a change added, with the unchanged code it copies as its partners', () => {
    writeSource('src/pasted.ts', reportFunction('pasted'));
    const result = runCheck(['--base', 'main']);
    expect(result.stdout).toContain('1 warnings (0 functions, 0 files, 1 duplicated blocks)');
    expect(result.stdout).toContain(
      'src/pasted.ts:1-12: duplicated lines 12 (max 9), also at src/report.ts:1-12, src/summary.ts:1-12\n'
    );
  });

  it('checks staged changes and commits made since the merge-base', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource('src/pasted.ts', reportFunction('pasted'));
    runGit(['add', '-A']);
    expect(hasViolations(['--base', 'main'])).toBe(true);
    runGit(['commit', '-q', '-m', 'paste']);
    expect(hasViolations(['--base', 'main'])).toBe(true);
  });

  it('limits the check to the changed files under the target', () => {
    writeSource('lib/pasted.ts', reportFunction('pasted'));
    expect(hasViolations(['--base', 'main', 'src'])).toBe(false);
    expect(runCheck(['--base', 'main', 'lib']).stdout).toContain('lib/pasted.ts:1-12: duplicated lines 12');
  });
});

/** A test file of `statementCount` assertions on the production code. */
function testCode(statementCount: number): string {
  const assertions = Array.from(
    { length: statementCount },
    (_, index) => `  expect(total([${index}])).toBe(${index});\n`
  );
  return `import { total } from '../src/calc';\n\nit('totals', () => {\n${assertions.join('')}});\n`;
}

describe('code-gauge check: test share', () => {
  interface ProjectReport {
    violations: {
      kind: string;
      file: string;
      level: string;
      testNcss: number;
      productionNcss: number;
      excessTestNcss?: number;
    }[];
  }

  /** The project violations of a check that completed: an incomplete one reports no share. */
  function projectViolations(args: string[]): ProjectReport['violations'] {
    const result = runCheck([...args, '--json']);
    expect(result.status, result.stderr).not.toBe(2);
    const report = JSON.parse(result.stdout) as ProjectReport;
    return report.violations.filter(({ kind }) => kind === 'project');
  }

  it('reports a project whose test code exceeds 30% of its production code, unless the config disables it', () => {
    writeSource('test/calc.test.ts', testCode(60));
    const [violation] = projectViolations([]);
    expect(violation).toMatchObject({ kind: 'project', file: '.', level: 'warning' });
    expect((violation?.testNcss ?? 0) * 100).toBeGreaterThan((violation?.productionNcss ?? 0) * 30);

    writeConfig({ rules: { ...baseConfig.rules, testNcssPercent: 'off' } });
    expect(projectViolations([])).toEqual([]);
  });

  it.each([
    ['the default limit', [], 0],
    ['an error limit looser than the warning limit', ['--error', 'testNcssPercent=50'], 0],
    // 375 production NCSS at 18.4% admit 69 test NCSS, which multiplying and flooring puts at 68.
    ['a fractional limit', ['--error', 'testNcssPercent=18.4'], 326],
  ])('names the least test NCSS whose deletion clears the share under %s', (_, limits, extraProduction) => {
    const constants = Array.from({ length: extraProduction }, (_, index) => `export const c${index} = ${index};\n`);
    writeSource('src/constants.ts', constants.join(''));
    writeSource('test/calc.test.ts', testCode(80));
    const [violation] = projectViolations(limits);
    if (extraProduction > 0) {
      expect(violation?.productionNcss).toBe(375);
    }
    const excess = violation?.excessTestNcss ?? 0;
    expect(excess).toBeGreaterThan(0);
    // Each assertion of the test file is one statement.
    writeSource('test/calc.test.ts', testCode(80 - excess + 1));
    expect(projectViolations(limits)).toHaveLength(1);
    writeSource('test/calc.test.ts', testCode(80 - excess));
    expect(projectViolations(limits)).toEqual([]);
  });

  it.skipIf(process.platform !== 'darwin')('counts a test git lists under two Unicode spellings once', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource('test/calc.test.ts', testCode(60));
    writeSource('test/single.test.ts', testCode(5));
    const [single] = projectViolations([]);
    rmSync(path.join(repoDir, 'test/single.test.ts'));
    const decomposed = 'test/cafe\u0301.test.ts';
    writeSource(decomposed, testCode(5));
    runGit(['-c', 'core.precomposeUnicode=false', 'add', '-A']);
    runGit(['commit', '-q', '-m', 'tests']);
    // Whatever the developer's setting, git and the check list the file precomposed too.
    runGit(['config', 'core.precomposeUnicode', 'true']);
    try {
      const listed = gitOutput(['ls-files', '--cached', '--others', '--exclude-standard', '-z', 'test']);
      expect(listed.split('\0').filter((file) => file.normalize('NFC') === 'test/caf\u00E9.test.ts')).toHaveLength(2);
      for (const args of [[], ['--include-tests']]) {
        expect(projectViolations(args)).toMatchObject([{ testNcss: single?.testNcss }]);
      }
    } finally {
      runGit(['config', '--unset', 'core.precomposeUnicode']);
    }
  });

  it.skipIf(process.platform !== 'darwin')(
    'counts a file two tracked spellings name once, as --include-tests does',
    () => {
      runGit(['checkout', '-q', '-b', 'feature']);
      const blob = gitOutput(['hash-object', '-w', '--stdin'], testCode(30)).trim();
      gitOutput(['update-index', '--index-info'], `100644 ${blob}\tTest/helper.ts\n100644 ${blob}\ttest/helper.ts\n`);
      runGit(['commit', '-q', '-m', 'colliding paths']);
      runGit(['checkout', '-q', '-f', 'HEAD', '--', '.']);
      expect(gitOutput(['ls-files', 'Test', 'test']).split('\n').filter(Boolean)).toHaveLength(2);
      // With tests included, the check measures the file once under the spelling it chooses.
      expect(projectViolations([])).toEqual(projectViolations(['--include-tests']));
    }
  );

  it.skipIf(process.platform !== 'darwin')(
    'chooses a targeted file among the spellings of the whole repository, as --include-tests does',
    () => {
      runGit(['checkout', '-q', '-b', 'feature']);
      writeSource('app/setup.ts', calc);
      writeSource('app/setup.test.ts', testCode(3));
      runGit(['add', '-A']);
      const blob = gitOutput(['hash-object', '-w', '--stdin'], calc.replaceAll('total', 'consume')).trim();
      gitOutput(['update-index', '--index-info'], `100644 ${blob}\tAPP/Source.ts\n100644 ${blob}\tapp/source.ts\n`);
      runGit(['commit', '-q', '-m', 'colliding packages']);
      runGit(['checkout', '-q', '-f', 'HEAD', '--', '.']);
      renameSync(path.join(repoDir, 'app/source.ts'), path.join(repoDir, 'app/SOURCE.ts'));
      expect(projectViolations(['app'])).toEqual(projectViolations(['app', '--include-tests']));
    }
  );

  it('counts a test file once a test-named link to it is listed first', () => {
    writeSource('test/z.test.ts', testCode(60));
    const [alone] = projectViolations([]);
    symlinkSync('z.test.ts', path.join(repoDir, 'test/a.test.ts'));
    expect(projectViolations([])).toMatchObject([{ kind: 'project', testNcss: alone?.testNcss }]);
  });

  it('counts test statements, not lines, so packing them onto one line keeps their share', () => {
    rmSync(path.join(repoDir, 'src'), { recursive: true, force: true });
    writeSource(
      'src/values.ts',
      Array.from({ length: 30 }, (_, index) => `export const n${index} = ${index};\n`).join('')
    );
    writeSource('test/values.test.ts', `${Array.from({ length: 10 }, (_, index) => `check(${index});`).join(' ')}\n`);
    expect(projectViolations([])).toMatchObject([{ kind: 'project', testNcss: 10, productionNcss: 30 }]);
  });

  it('accepts test code within its share', () => {
    writeSource('test/calc.test.ts', testCode(1));
    expect(projectViolations([])).toEqual([]);
  });

  it('reports the share with --base only for a change that touches a test under the target', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource('test/calc.test.ts', testCode(60));
    writeSource('test/old.test.ts', testCode(1));
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'tests']);
    writeSource('src/calc.ts', `${calc}export const offset = 1;\n`);
    expect(projectViolations(['--base', 'HEAD'])).toEqual([]);

    rmSync(path.join(repoDir, 'test/old.test.ts'));
    expect(projectViolations(['--base', 'HEAD']), 'a change that only deletes tests').toEqual([]);

    writeSource('test/calc.test.ts', testCode(59));
    expect(projectViolations(['--base', 'HEAD'])).toMatchObject([{ kind: 'project', level: 'warning' }]);
  });

  it('reports the share of a targeted directory with --base only for a test edited inside it', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource('app/calc.ts', calc);
    writeSource('app/test/calc.test.ts', testCode(60));
    writeSource('other/test/calc.test.ts', testCode(1));
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'packages']);
    writeSource('other/test/calc.test.ts', testCode(2));
    expect(projectViolations(['app', '--base', 'HEAD'])).toEqual([]);

    writeSource('app/test/calc.test.ts', testCode(59));
    expect(projectViolations(['app', '--base', 'HEAD'])).toMatchObject([{ kind: 'project', file: 'app' }]);
  });

  it('counts the files of a targeted test directory as tests, leaving no production code to compare', () => {
    writeSource('test/calc.test.ts', testCode(60));
    writeSource('test/helper.ts', calc);
    expect(projectViolations(['test'])).toEqual([]);
  });

  it.skipIf(runAsRoot)('reports no share while a production file cannot be read', () => {
    writeSource('test/calc.test.ts', testCode(10));
    chmodSync(path.join(repoDir, 'src', 'legacy.ts'), 0o000);
    try {
      const result = runCheck(['--json']);
      expect(result.status).toBe(2);
      expect((JSON.parse(result.stdout) as ProjectReport).violations.filter(({ kind }) => kind === 'project')).toEqual(
        []
      );
    } finally {
      chmodSync(path.join(repoDir, 'src', 'legacy.ts'), 0o644);
    }
  });

  it.skipIf(runAsRoot)(
    'leaves a branch check incomplete when an unchanged file under the target cannot be read',
    () => {
      runGit(['checkout', '-q', '-b', 'feature']);
      writeSource('test/calc.test.ts', testCode(60));
      writeSource('test/other.test.ts', testCode(1));
      runGit(['add', '-A']);
      runGit(['commit', '-q', '-m', 'tests']);
      writeSource('test/calc.test.ts', testCode(61));
      // Without ctime, git keeps a file whose permissions change out of its diff; an old mtime keeps
      // it from rereading the content, as it does for a file as recent as its index.
      runGit(['config', 'core.trustctime', 'false']);
      try {
        const past = new Date(Date.now() - 60_000);
        for (const file of ['src/legacy.ts', 'test/other.test.ts']) {
          utimesSync(path.join(repoDir, file), past, past);
        }
        runGit(['update-index', '-q', '--refresh']);
        // An unchanged production file and an unchanged test file the scan skips.
        for (const unreadable of ['src/legacy.ts', 'test/other.test.ts']) {
          chmodSync(path.join(repoDir, unreadable), 0o000);
          try {
            const diff = spawnSync('git', ['diff', '--name-only', 'HEAD'], { cwd: repoDir, encoding: 'utf8' });
            expect(diff.stdout.split('\n'), `git sees ${unreadable} unchanged`).not.toContain(unreadable);
            for (const args of [[], ['--include-tests']]) {
              const result = runCheck([...args, '--base', 'HEAD', '--json']);
              expect(result.status, `${unreadable} ${args.join(' ')}`).toBe(2);
              const report = JSON.parse(result.stdout) as { errors: string[]; warnings: string[] };
              expect(report.errors.filter((error) => error.startsWith(`${unreadable}:`))).toHaveLength(1);
              expect(report.warnings.filter((warning) => warning.startsWith(`${unreadable}:`))).toEqual([]);
            }
          } finally {
            chmodSync(path.join(repoDir, unreadable), 0o644);
          }
        }
      } finally {
        runGit(['config', '--unset', 'core.trustctime']);
      }
    },
    // Four checks of the repository, each a CLI process.
    60_000
  );

  it.skipIf(runAsRoot)('reports the share past an excluded directory it cannot read', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeConfig({ ...baseConfig, exclude: ['private/**'] });
    writeSource('private/ignored.ts', calc);
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'private']);
    writeSource('test/calc.test.ts', testCode(60));
    chmodSync(path.join(repoDir, 'private'), 0o000);
    try {
      const result = runCheck(['--json']);
      expect(result.status, result.stderr).toBe(0);
      expect((JSON.parse(result.stdout) as ProjectReport).violations).toContainEqual(
        expect.objectContaining({ kind: 'project' })
      );
    } finally {
      chmodSync(path.join(repoDir, 'private'), 0o755);
    }
  });

  it('counts no test git tracks behind a directory replaced by a symbolic link', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource('test/old.test.ts', testCode(60));
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'tests']);
    writeSource('.gitignore', 'local-tests/\n');
    mkdirSync(path.join(repoDir, 'local-tests'));
    writeFileSync(path.join(repoDir, 'local-tests', 'old.test.ts'), testCode(60));
    rmSync(path.join(repoDir, 'test'), { recursive: true });
    symlinkSync('local-tests', path.join(repoDir, 'test'));
    try {
      expect(projectViolations([])).toEqual([]);
    } finally {
      rmSync(path.join(repoDir, 'test'));
    }
  });

  it.skipIf(runAsRoot)('reports an unreadable file of a targeted test directory once', () => {
    writeSource('test/helper.ts', calc);
    chmodSync(path.join(repoDir, 'test', 'helper.ts'), 0o000);
    try {
      const report = JSON.parse(runCheck(['test', '--json']).stdout) as { errors: string[] };
      expect(report.errors.filter((error) => error.startsWith('test/helper.ts:'))).toHaveLength(1);
    } finally {
      chmodSync(path.join(repoDir, 'test', 'helper.ts'), 0o644);
    }
  });

  it.skipIf(runAsRoot)('keeps an unreadable sibling whose name extends the target out of its share', () => {
    writeSource('app/calc.ts', calc);
    writeSource('app/test/calc.test.ts', testCode(60));
    writeSource('app:legacy.ts', legacy);
    chmodSync(path.join(repoDir, 'app:legacy.ts'), 0o000);
    try {
      expect(projectViolations(['app'])).toMatchObject([{ kind: 'project', file: 'app' }]);
    } finally {
      chmodSync(path.join(repoDir, 'app:legacy.ts'), 0o644);
    }
  });

  it.skipIf(runAsRoot)('leaves a branch check incomplete when a changed test becomes unreachable', () => {
    runGit(['checkout', '-q', '-b', 'feature']);
    writeSource('app/calc.ts', calc);
    writeSource('app/test/calc.test.ts', testCode(60));
    runGit(['add', '-A']);
    runGit(['commit', '-q', '-m', 'tests']);
    writeSource('app/test/calc.test.ts', testCode(61));
    chmodSync(path.join(repoDir, 'app', 'test'), 0o000);
    try {
      expect(runCheck(['app', '--base', 'HEAD']).status).toBe(2);
      // Git pairs the unreachable test with a staged copy as a rename.
      writeSource('app/copied.ts', testCode(60));
      runGit(['add', 'app/copied.ts']);
      expect(runCheck(['app', '--base', 'HEAD']).status).toBe(2);
    } finally {
      chmodSync(path.join(repoDir, 'app', 'test'), 0o755);
    }
  });

  it.skipIf(runAsRoot)('leaves the check incomplete when a test file cannot be read', () => {
    writeSource('test/calc.test.ts', testCode(60));
    chmodSync(path.join(repoDir, 'test', 'calc.test.ts'), 0o000);
    try {
      const result = runCheck([]);
      expect(result.status).toBe(2);
      expect(result.stderr).toContain('Error: test/calc.test.ts: ');
    } finally {
      chmodSync(path.join(repoDir, 'test', 'calc.test.ts'), 0o644);
    }
  });

  it('counts the tests below a targeted directory the check otherwise skips', () => {
    writeSource('vendor/lib/app.ts', calc);
    writeSource('vendor/lib/test/app.test.ts', testCode(60));
    expect(projectViolations(['vendor'])).toMatchObject([{ kind: 'project', file: 'vendor' }]);
  });

  it('lists a project warning after the errors in the JSON report', () => {
    writeSource('test/calc.test.ts', testCode(1));
    const args = ['--error', 'testNcssPercent=off', '--warn', 'testNcssPercent=0', '--json'];
    const report = JSON.parse(runCheck([...args, '--error', 'fileNcss=0']).stdout) as ProjectReport;
    const levels = report.violations.map(({ level }) => level);
    expect(levels).toContain('error');
    expect(levels.lastIndexOf('error')).toBeLessThan(levels.indexOf('warning'));
    expect(report.violations.find(({ level }) => level === 'warning')?.kind).toBe('project');
  });

  it('measures no share in a sparse checkout, saying so', () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'code-gauge-check-sparse-'));
    try {
      const git = (...args: string[]): void => {
        expect(spawnSync('git', ['-C', dir, ...args], { encoding: 'utf8' }).status).toBe(0);
      };
      git('init', '-q', '-b', 'main');
      writeFileSync(path.join(dir, 'code-gauge.config.json'), '{}');
      mkdirSync(path.join(dir, 'src'));
      writeFileSync(path.join(dir, 'src', 'calc.ts'), calc);
      mkdirSync(path.join(dir, 'test'));
      writeFileSync(path.join(dir, 'test', 'calc.test.ts'), testCode(1));
      git('add', '-A');
      git('-c', 'user.name=t', '-c', 'user.email=t@example.com', '-c', 'commit.gpgsign=false', 'commit', '-qm', 'base');
      git('sparse-checkout', 'set', 'src');
      writeFileSync(path.join(dir, 'src', 'calc.test.ts'), testCode(60));
      const result = runCheck(['--base', 'HEAD', '--json', dir], dir);
      expect(result.status, result.stderr).toBe(0);
      const report = JSON.parse(result.stdout) as ProjectReport & { warnings: string[] };
      expect(report.violations.filter(({ kind }) => kind === 'project')).toEqual([]);
      expect(report.warnings).toContainEqual(expect.stringContaining('sparse checkout'));
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe('code-gauge check outside a git repository', () => {
  let plainDir: string;

  beforeAll(() => {
    plainDir = mkdtempSync(path.join(os.tmpdir(), 'code-gauge-check-plain-'));
    writeFileSync(path.join(plainDir, 'code-gauge.config.json'), '{}');
    // b.ts repeats only the statements inside the function that a.ts holds twice, so a.ts has two
    // clone ranges per copy: the whole function and the statements nested in it.
    const statements = reportFunction('first').split('\n').slice(1, 10).join('\n');
    writeFileSync(path.join(plainDir, 'a.ts'), `${reportFunction('first')}\n${reportFunction('second')}`);
    writeFileSync(
      path.join(plainDir, 'b.ts'),
      `export function digest(items: number[], label: string): string {\n  console.log(label);\n${statements}\n  return \`\${label}: \${weighted}\`;\n}\n`
    );
  });

  afterAll(() => {
    rmSync(plainDir, { recursive: true, force: true });
  });

  it('walks the target directory and reports overlapping duplicated ranges of a file as one block', () => {
    const result = runCheck(['--warn', 'duplicateLines=5', plainDir], plainDir);
    expect(result.stdout).toContain(`
warning: a.ts:1-12: duplicated lines 12 (max 4), also at a.ts:14-25, b.ts:1-13
warning: a.ts:14-25: duplicated lines 12 (max 4), also at a.ts:1-12, b.ts:1-13
warning: b.ts:1-13: duplicated lines 11 (max 4), also at a.ts:1-12, a.ts:14-25
`);
  });

  it('measures the duplicated blocks of a targeted file by their code lines too', () => {
    const padded = reportFunction('second').replaceAll(/^ {2}const /gmu, '  // A step.\n  const ');
    writeFileSync(path.join(plainDir, 'padded.ts'), `${reportFunction('first')}\n${padded}`);
    const result = runCheck(['--warn', 'duplicateLines=13', 'padded.ts'], plainDir);
    rmSync(path.join(plainDir, 'padded.ts'));
    expect(result.stdout).toBe('No threshold violations: 1 files, 2 functions checked.\n');
  });

  it('lists the copies of a duplicated block largest first', () => {
    // A copy of the statements only, which comments stretch over more lines than a full copy.
    const statements = reportFunction('partial').split('\n').slice(1, 10).join('\n  // A step.\n\n');
    const stdout = checkProject(['--warn', 'duplicateLines=5'], {
      'a.ts': `export function digest(items: number[], label: string): string {\n  console.log(label);\n${statements}\n  return \`\${label}: \${weighted}\`;\n}\n`,
      'm.ts': reportFunction('middle'),
      'z.ts': reportFunction('last'),
    });
    expect(stdout).toContain('m.ts:1-12: duplicated lines 12 (max 4), also at z.ts:1-12, a.ts:1-29\n');
  });

  it('does not list a place repeating only a part of a duplicated block among its copies', () => {
    const firstStatements = reportFunction('part').split('\n').slice(1, 7).join('\n');
    const stdout = checkProject(['--warn', 'duplicateLines=5'], {
      'part.ts': `export function head(items: number[], label: string): string {\n${firstStatements}\n  return \`\${label}: \${shifted}\`;\n}\n`,
      'twin.ts': reportFunction('twin'),
      'whole.ts': reportFunction('whole'),
    });
    expect(stdout).toContain(`
warning: part.ts:1-7: duplicated lines 7 (max 4), also at twin.ts:1-7, whole.ts:1-7
warning: twin.ts:1-12: duplicated lines 12 (max 4), also at whole.ts:1-12
warning: whole.ts:1-12: duplicated lines 12 (max 4), also at twin.ts:1-12
`);
  });

  it('measures a duplicated block by the lines its copy matches, not by a line only one of them holds', () => {
    const files = {
      'edited.ts': reportFunction('edited').replace('  const clamped =', '  console.log(shifted);\n  const clamped ='),
      'original.ts': reportFunction('original'),
    };
    expect(checkProject(['--warn', 'duplicateLines=5'], files)).toContain(`
warning: edited.ts:1-13: duplicated lines 12 (max 4), also at original.ts:1-12
warning: original.ts:1-12: duplicated lines 12 (max 4), also at edited.ts:1-13
`);
    expect(checkProject(['--warn', 'duplicateLines=13'], files)).toBe(
      'No threshold violations: 2 files, 2 functions checked.\n'
    );
  });

  it('lists a copy that shares lines exactly with another block at the size it resembles the block', () => {
    // withVisitor resembles withFrame and withMember as wholes, which also share their middle
    // lines exactly with each other.
    expect(checkProject([], { 'wrappers.tsx': wrapperFunctions })).toContain(`
warning: wrappers.tsx:1-21: duplicated lines 17 (max 14), also at wrappers.tsx:23-48, wrappers.tsx:50-72
warning: wrappers.tsx:23-48: duplicated lines 24 (max 14), also at wrappers.tsx:50-72, wrappers.tsx:1-21
warning: wrappers.tsx:50-72: duplicated lines 20 (max 14), also at wrappers.tsx:23-48, wrappers.tsx:1-21
`);
  });

  it('locates a block by the places repeating its parts when none copies it as a whole', () => {
    expect(checkProject(['--warn', 'duplicateLines=10'], { 'stitched.ts': stitchedFunctions })).toContain(
      'warning: stitched.ts:2-13: duplicated lines 12 (max 9), also at stitched.ts:28-35, stitched.ts:17-21\n'
    );
  });

  it('does not count the lines a near-miss copy adds as duplicated, in one file or across files', () => {
    const original = reportFunction('original');
    const edited = reportFunction('edited')
      .replace('  const shifted =', '  audit.scaled = scaled;\n  const shifted =')
      .replace('  const rounded =', '  audit.clamped = clamped;\n  const rounded =')
      .replace('  return weighted', '  audit.weighted = weighted;\n  return weighted');
    // Without gapped merging and with a minimum above the runs between the added lines, only the
    // resemblance of the functions as wholes matches them.
    const args = ['--duplication-max-gap-tokens', '0', '--duplication-min-tokens', '100'];
    // Of a two-token line, the separator alone pairs with one of the other copy.
    const stopped = reportFunction('edited').replaceAll(
      /^ {2}const (?:scaled|shifted|rounded) =/gmu,
      '  debugger;\n$&'
    );
    const layouts: Record<string, string>[] = [
      { 'edited.ts': edited, 'original.ts': original },
      { 'both.ts': `${edited}\n${original}` },
      { 'edited.ts': stopped, 'original.ts': original },
      { 'both.ts': `${stopped}\n${original}` },
    ];
    for (const files of layouts) {
      const report = (limit: number): string => checkProject([...args, '--warn', `duplicateLines=${limit}`], files);
      expect(report(12).match(/duplicated lines 12 /gu)).toHaveLength(2);
      expect(report(13)).toMatch(/^No threshold violations/u);
    }
  });

  it('reports a block another file copies as one block, whatever copies of each other it holds', () => {
    const report = checkProject(['--warn', 'duplicateLines=8'], { 'a.ts': branchChain, 'b.ts': branchChain });
    expect(report).toContain('warning: a.ts:1-31: duplicated lines 31 (max 7), also at b.ts:1-31\n');
    expect(report).toContain('warning: b.ts:1-31: duplicated lines 31 (max 7), also at a.ts:1-31\n');
    expect(report).toContain('2 duplicated blocks');
  });

  it('reports copies of each other that share a line as blocks of their own', () => {
    expect(checkProject(['--warn', 'duplicateLines=8'], { 'chain.ts': branchChain })).toContain(`
warning: chain.ts:2-11: duplicated lines 10 (max 7), also at chain.ts:11-20, chain.ts:20-29
warning: chain.ts:11-20: duplicated lines 10 (max 7), also at chain.ts:2-11, chain.ts:20-29
warning: chain.ts:20-29: duplicated lines 10 (max 7), also at chain.ts:2-11, chain.ts:11-20
`);
  });

  it('exits 2 with --base', () => {
    const result = runCheck(['--base', 'main', plainDir], plainDir);
    expect(result.status).toBe(2);
    expect(result.stderr).toContain('not a git repository');
  });
});

describe('code-gauge check: unmeasurable input', () => {
  it.each([[['missing']], [['--base', 'main', 'missing']], [['--base', 'no-such-ref']]])('exits 2 for %j', (args) => {
    const result = runCheck(args);
    expect(result.status).toBe(2);
    expect(result.stdout).toBe('');
    expect(result.stderr).toMatch(/^Error: /u);
  });

  it('measures a targeted directory whose name the scan skips elsewhere, with or without --base', () => {
    writeSource('vendor/legacy.ts', legacy);
    expect(runCheck([]).stdout).not.toContain('vendor/legacy.ts');
    const line = 'vendor/legacy.ts:1-21 decide:';
    expect(runCheck(['vendor']).stdout).toContain(line);
    expect(runCheck(['--base', 'main', 'vendor']).stdout).toContain(line);
  });

  it.each(['build', 'build/deep'])(
    'exits 2 for the git-ignored directory %s, while a git-ignored file is checked',
    (target) => {
      writeSource('.gitignore', 'build/\n');
      writeSource('build/deep/legacy.ts', legacy);
      for (const args of [[target], ['--base', 'main', target]]) {
        const result = runCheck(args);
        expect(result.status).toBe(2);
        expect(result.stderr).toContain(`${target}: git ignores this directory`);
      }
      expect(runCheck(['build/deep/legacy.ts']).stdout).toContain('build/deep/legacy.ts:1-21 decide:');
    }
  );

  it('passes a directory whose only sources are git-ignored build output', () => {
    writeSource('.gitignore', 'site/\n');
    writeSource('docs/site/app.ts', legacy);
    writeSource('docs/README.md', '# docs\n');
    const result = runCheck(['docs']);
    expect(result.status).toBe(0);
    expect(result.stdout).toBe('No threshold violations: 0 files, 0 functions checked.\n');
  });

  it('exits 2 for a targeted file of an unsupported type', () => {
    writeSource('notes.txt', 'plain text\n');
    for (const args of [['notes.txt'], ['--base', 'main', 'notes.txt']]) {
      const result = runCheck(args);
      expect(result.status).toBe(2);
      expect(result.stdout).toBe('');
      expect(result.stderr).toBe('Error: notes.txt: unsupported file type\n');
    }
  });

  it.skipIf(runAsRoot)('exits 2 without claiming a pass when a file cannot be read', () => {
    writeSource('src/locked.ts', calc);
    chmodSync(path.join(repoDir, 'src', 'locked.ts'), 0o000);
    for (const args of [[], ['--base', 'main']]) {
      const result = runCheck(args);
      expect(result.status).toBe(2);
      expect(result.stdout).toMatch(/^Check could not complete: 1 measurement failures/u);
      expect(result.stderr).toContain('src/locked.ts');
    }
  });
});
