import { execFileSync } from 'node:child_process';
import { readdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';

import { z } from 'zod';

const packageRoot = path.join(import.meta.dirname, '..');
const distDirPath = path.join(packageRoot, 'dist');
const outDirPath = path.join(packageRoot, '.tmp', 'cli');
const sourceMapPrefix = '//# sourceMappingURL=data:application/json;charset=utf-8;base64,';

// The CLI is one file, unlike the library: a library build would put the bundled packages into a `node_modules`
// directory below dist, whose files have no package.json telling Node.js that they are ES modules.
execFileSync('bun', ['build-ts', 'app', '-i', 'src/cli.ts', '-o', outDirPath], { cwd: packageRoot, stdio: 'inherit' });

const bundle = await readFile(path.join(outDirPath, 'cli.js'), 'utf8');
const [code, encodedMap, ...rest] = bundle.split(sourceMapPrefix);
if (!code || !encodedMap || rest.length > 0)
  throw new Error('Expected exactly one inline source map in the CLI bundle.');
const { sources } = z
  .object({ sources: z.array(z.string()) })
  .parse(JSON.parse(Buffer.from(encodedMap.trim(), 'base64').toString()));

await writeFile(path.join(distDirPath, 'cli.js'), code, { mode: 0o755 });
await writeFile(path.join(distDirPath, 'THIRD-PARTY-NOTICES.txt'), await createNotices(sources));

/** The license texts of the packages whose code the bundle contains, which their licenses require a copy to carry. */
async function createNotices(sources: string[]): Promise<string> {
  const packageDirPaths = new Set(
    sources.flatMap((source) => /^.*node_modules\/(?:@[^/]+\/)?[^/]+/u.exec(source)?.[0] ?? [])
  );
  const sections = await Promise.all(
    [...packageDirPaths].toSorted().map(async (relativePath) => {
      const packageDirPath = path.resolve(outDirPath, relativePath);
      const { name, version } = z
        .object({ name: z.string(), version: z.string() })
        .parse(JSON.parse(await readFile(path.join(packageDirPath, 'package.json'), 'utf8')));
      const allFileNames = await readdir(packageDirPath);
      const fileNames = allFileNames.filter((file) => /^(?:licen[cs]e|copying|notice)/iu.test(file));
      if (fileNames.length === 0) throw new Error(`${name}@${version} is bundled but contains no license file.`);
      const texts = await Promise.all(fileNames.map((file) => readFile(path.join(packageDirPath, file), 'utf8')));
      return `${name} ${version}\n\n${texts.map((text) => text.trim()).join('\n\n')}\n`;
    })
  );
  return `dist/cli.js contains code of the following packages.\n\n${sections.join(`\n${'='.repeat(100)}\n\n`)}`;
}
