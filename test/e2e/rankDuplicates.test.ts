import path from 'node:path';

import { expect, it } from 'vitest';

import { resolveDuplicationOptions } from '../../src/duplication.js';
import { rankDuplicates } from '../../src/rankDuplicates.js';
import { addCrossFileDuplication, scanListedFiles } from '../../src/scan.js';
import { fixturesDir } from './fixtureCorpus.js';

it('keeps the full local decoder pair when only a fragment repeats across headers', async () => {
  const file = 'nlohmann-json-json.hpp';
  const options = { duplication: resolveDuplicationOptions(), includeTests: false };
  const scan = await scanListedFiles(path.join(fixturesDir, 'oss'), [file, 'nlohmann-json-json_v3_10_5.hpp'], options);
  addCrossFileDuplication(scan, options);
  const { ranked } = rankDuplicates(scan, 0);
  expect(ranked).toContainEqual(
    expect.objectContaining({
      occurrences: [
        expect.objectContaining({ file, startLine: 9975, endLine: 10_021 }),
        expect.objectContaining({ file, startLine: 11_518, endLine: 11_568 }),
      ],
    })
  );
}, 120_000);
