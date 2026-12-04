import { spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { afterEach, describe, expect, it } from 'vitest';

const launcher = 'scripts/svelte-mcp.mjs';
// Fail fetch deterministically even when the test machine has network access.
const offline = [
	'--import',
	'data:text/javascript,' +
		encodeURIComponent('globalThis.fetch = async () => { throw new TypeError("fetch failed"); };'),
	launcher
];
const forbidden = [
	'--import',
	'data:text/javascript,' +
		encodeURIComponent(
			'globalThis.fetch = async () => new Response("Forbidden", { status: 403 });'
		),
	launcher
];
const component = '<img src="x">';
let temp: string | undefined;

afterEach(() => {
	if (temp) rmSync(temp, { recursive: true, force: true });
	temp = undefined;
});

describe('offline Svelte MCP launcher', () => {
	it.each([offline, forbidden])(
		'runs the local autofixer CLI and reports real compiler issues',
		(...fetchArgs) => {
			temp = mkdtempSync(join(process.cwd(), 'node_modules/.svelte-mcp-test-'));
			const file = join(temp, 'Component.svelte');
			writeFileSync(file, component);
			const run = spawnSync('node', [...fetchArgs, 'svelte-autofixer', file], {
				encoding: 'utf8',
				timeout: 15_000
			});
			expect(run.status, run.stderr).toBe(0);
			expect(run.stdout).toContain('Detected file path');
			expect(run.stdout).toContain('issues:');
			expect(run.stdout).toContain('a11y_missing_attribute');
			expect(run.stdout).toContain('suggestions:');
			expect(run.stderr).not.toContain('UnhandledPromiseRejection');
		},
		20_000
	);

	it.each([['list-sections'], ['get-documentation', '$state']])(
		'reports an explicit offline CLI error for %s',
		(...args) => {
			const run = spawnSync('node', [...offline, ...args], {
				encoding: 'utf8',
				timeout: 15_000
			});
			expect(run.status).toBe(1);
			expect(run.stderr).toContain('Svelte documentation unavailable (network or offline)');
			expect(run.stderr).not.toContain('UnhandledPromiseRejection');
		},
		20_000
	);

	it.each([offline, forbidden])(
		'serves JSON-RPC and remains usable after documentation failures',
		async (...fetchArgs) => {
			const child = spawn('node', fetchArgs, { stdio: ['pipe', 'pipe', 'pipe'] });
			const lines = createInterface({ input: child.stdout });
			const replies = lines[Symbol.asyncIterator]();
			let stderr = '';
			child.stderr.on('data', (chunk) => (stderr += String(chunk)));
			// Ensure cleanup also happens if a broken server never answers.
			const timer = setTimeout(() => child.kill('SIGKILL'), 15_000);
			let id = 0;
			async function call(method: string, params: object = {}) {
				child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: ++id, method, params }) + '\n');
				const reply = await replies.next();
				if (reply.done) throw new Error('MCP exited before responding: ' + stderr);
				const value = JSON.parse(reply.value);
				expect(value.id).toBe(id);
				expect(value.jsonrpc).toBe('2.0');
				expect(value.error).toBeUndefined();
				return value.result;
			}
			try {
				expect(
					await call('initialize', {
						protocolVersion: '2025-03-26',
						capabilities: {},
						clientInfo: { name: 'offline-test', version: '1.0.0' }
					})
				).toHaveProperty('serverInfo');
				child.stdin.write(
					JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' }) + '\n'
				);
				expect((await call('tools/list')).tools).toEqual(
					expect.arrayContaining([expect.objectContaining({ name: 'svelte-autofixer' })])
				);
				for (const [name, args] of [
					['list-sections', {}],
					['get-documentation', { section: '$state' }]
				]) {
					const result = await call('tools/call', { name, arguments: args });
					expect(result.isError).toBe(true);
					expect(JSON.stringify(result.content)).toContain('Svelte documentation unavailable');
				}
				const result = await call('tools/call', {
					name: 'svelte-autofixer',
					arguments: { code: component, desired_svelte_version: '5' }
				});
				expect(result.isError).not.toBe(true);
				expect(result.structuredContent.issues.join(' ')).toContain('a11y_missing_attribute');
				expect(result.structuredContent.suggestions).toEqual(expect.any(Array));
				expect(stderr).not.toContain('UnhandledPromiseRejection');
			} finally {
				clearTimeout(timer);
				lines.close();
				child.stdin.end();
				child.kill();
			}
		},
		20_000
	);
});
