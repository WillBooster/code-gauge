import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';

import { withRetry } from '@willbooster/shared-lib';
import { expect, test } from 'vitest';
import { z } from 'zod';

const OssDir = path.join(import.meta.dirname, '..', 'fixtures', 'oss');
const ManifestName = 'manifest.json';
// Holds the license texts and notices of the fixtures, which no check here reads.
const LicenseDir = 'LICENSES';

const manifest = z
  .array(
    z.strictObject({
      file: z.string(),
      repository: z.string().regex(/^https:\/\/github\.com\/[\w.-]+\/[\w.-]+$/),
      // A commit ID, unlike a tag or a branch, always names the same content.
      commit: z.string().regex(/^[\da-f]{40}$/),
      path: z.string(),
      license: z.string(),
    })
  )
  .parse(JSON.parse(readFileSync(path.join(OssDir, ManifestName), 'utf8')));

test('the manifest lists every OSS fixture', () => {
  const files = readdirSync(OssDir, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && !entry.name.startsWith('.'))
    .map((entry) => path.relative(OssDir, path.join(entry.parentPath, entry.name)).replaceAll(path.sep, '/'))
    .filter((name) => !name.startsWith(`${LicenseDir}/`) && name !== ManifestName && name !== 'README.md');
  const listed = manifest.map((entry) => entry.file);
  expect(listed.toSorted()).toEqual(files.toSorted());
});

test.each(manifest)('$file is what its origin publishes', { timeout: 180_000 }, async (entry) => {
  const published = await fetchPublishedFile(entry.repository, entry.commit, entry.path);
  const kept = readFileSync(path.join(OssDir, entry.file));
  expect(withLfLineEndings(kept).equals(withLfLineEndings(published))).toBe(true);
});

// Git stores text files with LF line endings here, so a copy may differ from its origin in line endings alone.
function withLfLineEndings(content: Buffer): Buffer {
  return Buffer.from(content.toString('latin1').replaceAll('\r\n', '\n'), 'latin1');
}

class AnsweredError extends Error {}

async function fetchPublishedFile(repository: string, commit: string, filePath: string): Promise<Buffer> {
  const url = `${repository}/raw/${commit}/${filePath
    .split('/')
    .map((segment) => encodeURIComponent(segment))
    .join('/')}`;
  return withRetry(
    async () => {
      // The deadline covers the body too: a stalled download counts as an unreachable host.
      const response = await fetch(url, { signal: AbortSignal.timeout(15_000) });
      if (response.ok) return Buffer.from(await response.arrayBuffer());
      // A missing file is an answer; only an unreachable or overloaded host is worth another attempt.
      const retryable = response.status === 429 || response.status >= 500;
      throw new (retryable ? Error : AnsweredError)(`${url}: ${response.status}`);
    },
    { retryCount: 3, shouldRetry: (error) => !(error instanceof AnsweredError), sleepMilliseconds: 2000 }
  );
}
