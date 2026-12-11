import js from '@eslint/js';
import stylistic from '@stylistic/eslint-plugin';
import prettier from 'eslint-config-prettier';
import ts from 'typescript-eslint';

const config: ReturnType<typeof ts.config> = [
    js.configs.recommended,
    ...ts.configs.recommended,
    prettier,
    {
        // The standalone page and its dev hub are not part of the bundle (`src/index.ts`).
        files: ['src/**/*.ts'],
        ignores: ['src/standalone/**'],
        rules: {
            'no-restricted-imports': [
                'error',
                {
                    patterns: [
                        {
                            group: ['**/standalone', '**/standalone/*'],
                            message: 'src/standalone is dev-only; the bundle must not import it.'
                        }
                    ]
                }
            ]
        }
    },
    {
        plugins: {
            '@stylistic': stylistic
        },

        languageOptions: {
            parser: ts.parser,
            ecmaVersion: 5,
            sourceType: 'script',

            parserOptions: {
                project: './tsconfig.json'
            }
        },

        rules: {
            '@typescript-eslint/no-unused-vars': [
                'error',
                {
                    args: 'all',
                    argsIgnorePattern: '^_',
                    caughtErrors: 'all',
                    caughtErrorsIgnorePattern: '^_',
                    destructuredArrayIgnorePattern: '^_',
                    varsIgnorePattern: '^_',
                    ignoreRestSiblings: true
                }
            ],
            '@stylistic/quotes': ['error', 'single', { avoidEscape: true }],
            '@typescript-eslint/no-floating-promises': ['error'],
            '@typescript-eslint/no-misused-promises': ['error']
        }
    },
    {
        ignores: ['node_modules/', 'dist/', 'pkg/', 'src/wasm-types/', 'src/wasm-build/']
    }
];
export default config;
