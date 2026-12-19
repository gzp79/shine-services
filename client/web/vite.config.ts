import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import { wasmPackPlugin } from './vite-plugin-wasm-pack';

export default defineConfig(({ command }) => {
    const debug = command === 'serve';
    const heapProfiling = process.env.HEAP_PROFILING ? process.env.HEAP_PROFILING === 'true' : command === 'serve';

    return {
        plugins: [wasmPackPlugin({ profiling: heapProfiling, debugSymbols: debug })],
        resolve: {
            alias: {
                '#game-bindings': fileURLToPath(new URL('../game-bindings/index.ts', import.meta.url)),
                '#stream-client': fileURLToPath(new URL('../stream-client/index.ts', import.meta.url))
            }
        },
        define: {
            'import.meta.env.VITE_HEAP_PROFILING': JSON.stringify(heapProfiling)
        },
        server:
            command === 'serve'
                ? {
                      host: 'local.scytta.com',
                      port: 5173,
                      strictPort: true,
                      // The shared game bindings live next to the web client.
                      fs: { allow: ['.', '../game-bindings'] },
                      https: {
                          cert: readFileSync(fileURLToPath(new URL('../../certificates/scytta.crt', import.meta.url))),
                          key: readFileSync(fileURLToPath(new URL('../../certificates/scytta.key', import.meta.url)))
                      }
                  }
                : undefined,
        build:
            command === 'build'
                ? {
                      lib: {
                          entry: fileURLToPath(new URL('./src/index.ts', import.meta.url)),
                          fileName: 'shine-web',
                          formats: ['es']
                      }
                  }
                : {},
        test: {
            environment: 'node',
            include: ['src/**/*.test.ts', '../stream-client/**/*.test.ts', '../game-bindings/**/*.test.ts'],
            resolve: {
                alias: {
                    // That folder has no node_modules of its own.
                    vitest: fileURLToPath(new URL('./node_modules/vitest', import.meta.url)),
                    '#wasm': fileURLToPath(new URL('./pkg/shine_game.js', import.meta.url))
                }
            }
        }
    };
});
