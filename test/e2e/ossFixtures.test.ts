import { readFileSync } from 'node:fs';
import path from 'node:path';

import { forEachConcurrently, withRetry } from '@willbooster/shared-lib';
import { expect, test } from 'vitest';
import { z } from 'zod';

const OssDir = path.join(import.meta.dirname, '..', 'fixtures', 'oss');

const manifest = z
  .array(
    z.strictObject({
      file: z.string(),
      repository: z.string().regex(/^https:\/\/github\.com\/[\w.-]+\/[\w.-]+$/),
      commit: z.string().regex(/^[\da-f]{40}$/),
      path: z.string().refine((value) => value.split('/').every((segment) => !['', '.', '..'].includes(segment))),
    })
  )
  .parse(JSON.parse(readFileSync(path.join(OssDir, 'manifest.json'), 'utf8')));

test('every OSS fixture is what its origin publishes', { timeout: 180_000 }, async () => {
  await forEachConcurrently(manifest, 12, async (entry) => {
    const published = await fetchPublishedFile(entry.repository, entry.commit, entry.path);
    const kept = readFileSync(path.join(OssDir, entry.file));
    expect(kept.equals(published), entry.file).toBe(true);
  });
});

async function fetchPublishedFile(repository: string, commit: string, filePath: string): Promise<Buffer> {
  const repo = new URL(repository).pathname;
  const file = filePath.split('/').map(encodeURIComponent).join('/');
  return withRetry(
    async (failedCount) => {
      const url =
        failedCount === 1
          ? `https://api.github.com/repos${repo}/contents/${file}?ref=${commit}`
          : `https://raw.githubusercontent.com${repo}/${commit}/${file}`;
      try {
        const response = await fetch(url, {
          headers: { Accept: 'application/vnd.github.raw+json' },
          signal: AbortSignal.timeout(15_000),
        });
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        return Buffer.from(await response.arrayBuffer());
      } catch (error) {
        throw new Error(`Failed to download ${url}`, { cause: error });
      }
    },
    { retryCount: 3, sleepMilliseconds: 2000 }
  );
}
