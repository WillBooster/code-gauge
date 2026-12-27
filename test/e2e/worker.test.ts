import path from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { createTestHarness, type TestHarness } from 'wrangler';

import * as codeGauge from '../../src/index.js';
import { run } from '../helpers/globalSetup.js';
import { loadFixtureCorpus } from './fixtureCorpus.js';

type WorkerApi = {
  [Name in 'measureCode' | 'collectCrossFileDuplicationFileData' | 'collectFunctionTokenSequences']: (
    ...args: Parameters<(typeof codeGauge)[Name]>
  ) => Promise<ReturnType<(typeof codeGauge)[Name]>>;
};

let server: TestHarness | undefined;
let worker: WorkerApi;

beforeAll(async () => {
  // Built here rather than in the global setup, so that other tests need no WASI toolchain.
  run(path.join(import.meta.dirname, '..', '..'), 'bun', ['run', 'build-wasm'], 1_200_000);
  server = createTestHarness({
    workers: [{ configPath: path.join(import.meta.dirname, 'worker', 'wrangler.jsonc') }],
  });
  await server.listen();
  worker = (await server.getWorker().getExport()) as unknown as WorkerApi;
}, 1_320_000);

afterAll(async () => {
  await server?.close();
});

describe('Cloudflare Workers', () => {
  describe.each(loadFixtureCorpus({ includeOss: true }))('$name', ({ code, language, name }) => {
    const options = { language, includeSyntaxTree: true };
    const timeout = name.startsWith('oss/nlohmann-json-json') ? 900_000 : 300_000;

    it(
      'matches the N-API metrics and cross-file data',
      async () => {
        // Miniflare can block the calling thread until a Worker method returns, so start the native job first.
        const [native, metrics, crossFileData] = await Promise.all([
          codeGauge.defaultMeasurer.measureWithCrossFileDataAsync(code, options),
          worker.measureCode(code, options),
          worker.collectCrossFileDuplicationFileData(code, options),
        ]);
        expect(metrics).toEqual(native.metrics);
        expect(crossFileData).toEqual(native.crossFileData);
      },
      timeout
    );

    it(
      'matches the N-API function token sequences',
      async () => {
        expect(await worker.collectFunctionTokenSequences(code, options)).toEqual(
          codeGauge.collectFunctionTokenSequences(code, options)
        );
      },
      timeout
    );
  });

  it('measures nested C++ namespaces within 128 MiB of WebAssembly memory', () => {
    const measure = `
      import { readFileSync } from 'node:fs';
      import { measureCode } from './dist/index.js';
      import { setNativeBinding } from './dist/nativeMetrics.js';
      import { createWasmBinding } from './dist/wasmBinding.js';

      setNativeBinding(createWasmBinding(new WebAssembly.Module(readFileSync('native/code-gauge.wasm'))));
      const openings = 'namespace a {\\n'.repeat(5000) + 'inline namespace b {\\n'.repeat(1000);
      const definitions = Array.from({ length: 7000 }, (_, i) => 'int f' + i + '() {}\\n').join('');
      const guard = '#ifdef FEATURE\\n';
      const scopes = ('namespace n' + 'a'.repeat(365) + ' {\\n').repeat(40);
      const outside = (body) => guard + scopes + '#endif\\n#ifndef FEATURE\\n' + body + '#endif\\n' +
        guard + '}\\n'.repeat(40) + '#endif\\n';
      const wrapped = '#ifdef WRAP\\nnamespace small {\\n#endif\\n' + definitions + '#ifdef WRAP\\n}\\n#endif\\n';
      for (const [code, owner] of [
        ['#if 0\\n' + openings + '#endif\\n' + definitions, undefined],
        [outside(definitions), undefined],
        [outside(wrapped), 'small'],
      ]) {
        const { functions } = measureCode(code, { language: 'cpp' });
        if (functions.length !== 7000 || functions.some((fn) => fn.containerName !== owner)) {
          throw new Error('Unexpected function scope');
        }
      }
    `;
    run(
      path.join(import.meta.dirname, '..', '..'),
      process.execPath,
      ['--wasm-max-mem-pages=2048', '--input-type=module', '--eval', measure],
      60_000
    );
  }, 60_000);

  it('measures deeply nested code', async () => {
    const code = `function f() { return ${'('.repeat(3000)}1${')'.repeat(3000)}; }`;
    expect(await worker.measureCode(code, { language: 'javascript' })).toEqual(
      codeGauge.measureCode(code, { language: 'javascript' })
    );
  }, 60_000);

  it('reports errors raised by the native code and keeps measuring afterwards', async () => {
    const tooDeep = `const x = ${'('.repeat(6000)}1${')'.repeat(6000)};`;
    await expect(async () => worker.measureCode(tooDeep, { language: 'javascript' })).rejects.toThrow(
      'tree depth exceeds'
    );
    // Beyond the runtime's stack limit, which is below the native depth limit, the module traps.
    const deep = `function f() { return ${'('.repeat(4990)}1${')'.repeat(4990)}; }`;
    await expect(async () => worker.measureCode(deep, { language: 'javascript' })).rejects.toThrow(
      'WebAssembly module crashed'
    );
    const code = 'const s = "\uD800";';
    expect(await worker.measureCode(code, { language: 'javascript' })).toEqual(
      codeGauge.measureCode(code, { language: 'javascript' })
    );
  }, 60_000);

  it('handles long constant multiplication chains without crashing WebAssembly', async () => {
    const mulNegChain = `#if X${' * -3'.repeat(100)}\nint f(void) { return 1; }\n#endif\n`;
    const mulDenseChain = `#if X${' * 0x5555555555555555'.repeat(900)}\nint f(void) { return 1; }\n#endif\n`;
    for (const code of [mulNegChain, mulDenseChain]) {
      try {
        const metrics = await worker.measureCode(code, { language: 'c' });
        expect(metrics.functions.length).toBeGreaterThanOrEqual(0);
      } catch (error) {
        expect(error).toBeInstanceOf(Error);
        expect((error as Error).message).toContain('could not decide which preprocessor configurations are feasible');
      }
    }
  }, 60_000);
});
