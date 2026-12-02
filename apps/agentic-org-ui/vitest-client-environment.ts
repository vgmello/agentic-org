import type { Environment } from 'vitest/environments';

/**
 * Node globals with Svelte's client runtime, for unit tests whose effects must run. A test file opts in
 * with `// @vitest-environment vitest-client-environment` (Vitest resolves the name from the project
 * root). The default `node` environment loads the server runtime, where `$effect` never runs.
 */
export default {
	name: 'svelte-client',
	viteEnvironment: 'client',
	setup: () => ({ teardown() {} })
} satisfies Environment;
