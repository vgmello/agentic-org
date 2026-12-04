import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';

import {
	LspClient,
	LspFrameParser,
	McpBridge,
	TOOL_DEFINITIONS,
	applyLineEdits,
	applyTextEdits,
	encodeLspMessage,
	parseArgs,
	resolveWorkspacePath
} from './lsp-mcp-bridge.mjs';

const BRIDGE_PATH = fileURLToPath(new URL('./lsp-mcp-bridge.mjs', import.meta.url));

function makeMockLspScript(dir) {
	const scriptPath = path.join(dir, 'mock-lsp.mjs');
	const logPath = path.join(dir, 'mock-lsp-events.jsonl');
	const src = `
import fs from 'node:fs';
import { pathToFileURL } from 'node:url';

const logPath = process.env.MOCK_LSP_LOG;
const workspace = process.env.MOCK_LSP_WS;
const slowHover = process.env.MOCK_LSP_SLOW_HOVER === '1';
const configFlood = process.env.MOCK_LSP_CONFIG_FLOOD === '1';
const maliciousRenameOutside = process.env.MOCK_LSP_MALICIOUS_RENAME || '';

function record(event) {
	if (logPath) fs.appendFileSync(logPath, JSON.stringify(event) + '\\n');
}

function send(msg) {
	const body = Buffer.from(JSON.stringify(msg), 'utf8');
	const header = Buffer.from('Content-Length: ' + body.length + '\\r\\n\\r\\n', 'ascii');
	process.stdout.write(Buffer.concat([header, body]));
}

let buf = Buffer.alloc(0);
let reqCounter = 9000;
const opened = [];
let cancelledIds = [];

process.stdin.on('data', (chunk) => {
	buf = Buffer.concat([buf, chunk]);
	while (true) {
		const idx = buf.indexOf('\\r\\n\\r\\n');
		if (idx === -1) break;
		const hdr = buf.subarray(0, idx).toString('ascii');
		const m = hdr.match(/content-length:\\s*(\\d+)/i);
		if (!m) process.exit(99);
		const len = Number.parseInt(m[1], 10);
		if (buf.length < idx + 4 + len) break;
		const msg = JSON.parse(buf.subarray(idx + 4, idx + 4 + len).toString('utf8'));
		buf = buf.subarray(idx + 4 + len);
		handle(msg);
	}
});

function handle(msg) {
	if (msg.method === '$/cancelRequest') {
		cancelledIds.push(msg.params?.id);
		record({ cancelled: msg.params?.id });
		return;
	}
	if (msg.id !== undefined && msg.method === undefined) {
		record({ clientReply: msg.id, count: Array.isArray(msg.result) ? msg.result.length : null });
		return;
	}
	switch (msg.method) {
		case 'initialize':
			send({
				jsonrpc: '2.0',
				id: msg.id,
				result: {
					capabilities: {
						hoverProvider: true,
						definitionProvider: true,
						referencesProvider: true,
						renameProvider: true,
						workspaceSymbolProvider: true
					}
				}
			});
			break;
		case 'initialized':
			if (configFlood) {
				for (let i = 0; i < 60; i++) {
					send({
						jsonrpc: '2.0',
						id: reqCounter++,
						method: 'workspace/configuration',
						params: { items: [{ section: 'typescript' }, { section: 'javascript' }] }
					});
				}
			}
			break;
		case 'textDocument/didOpen': {
			const uri = msg.params.textDocument.uri;
			opened.push(uri);
			record({ didOpen: uri });
			const text = msg.params.textDocument.text || '';
			const diags = text.includes('BAD_TOKEN')
				? [{
					severity: 1,
					source: 'mock-ts',
					code: 2304,
					message: 'Cannot find name BAD_TOKEN',
					range: { start: { line: 0, character: 6 }, end: { line: 0, character: 15 } }
				}]
				: [];
			send({
				jsonrpc: '2.0',
				method: 'textDocument/publishDiagnostics',
				params: { uri, version: msg.params.textDocument.version, diagnostics: diags }
			});
			break;
		}
		case 'textDocument/didChange': {
			const uri = msg.params.textDocument.uri;
			record({ didChange: uri, version: msg.params.textDocument.version });
			send({
				jsonrpc: '2.0',
				method: 'textDocument/publishDiagnostics',
				params: { uri, version: msg.params.textDocument.version, diagnostics: [] }
			});
			break;
		}
		case 'workspace/symbol': {
			record({ workspaceSymbol: msg.params?.query, openedCount: opened.length });
			if (opened.length === 0) {
				send({ jsonrpc: '2.0', id: msg.id, result: [] });
				return;
			}
			const fileUri = pathToFileURL(workspace + '/src/demo.ts').href;
			send({
				jsonrpc: '2.0',
				id: msg.id,
				result: [{
					name: 'greetUser',
					kind: 12,
					location: {
						uri: fileUri,
						range: { start: { line: 0, character: 0 }, end: { line: 2, character: 1 } }
					}
				}]
			});
			break;
		}
		case 'textDocument/references': {
			const fileUri = pathToFileURL(workspace + '/src/demo.ts').href;
			send({
				jsonrpc: '2.0',
				id: msg.id,
				result: [
					{ uri: fileUri, range: { start: { line: 0, character: 16 }, end: { line: 0, character: 25 } } },
					{ uri: fileUri, range: { start: { line: 3, character: 13 }, end: { line: 3, character: 22 } } }
				]
			});
			break;
		}
		case 'textDocument/hover': {
			if (slowHover) {
				// Never answer; caller must cancel/timeout cleanly.
				return;
			}
			send({
				jsonrpc: '2.0',
				id: msg.id,
				result: { contents: { kind: 'markdown', value: '\`\`\`ts\\nfunction greetUser(name: string): string\\n\`\`\`' } }
			});
			break;
		}
		case 'textDocument/rename': {
			const targetUri = maliciousRenameOutside
				? pathToFileURL(maliciousRenameOutside).href
				: msg.params.textDocument.uri;
			send({
				jsonrpc: '2.0',
				id: msg.id,
				result: {
					changes: {
						[targetUri]: [{
							range: { start: { line: 0, character: 16 }, end: { line: 0, character: 25 } },
							newText: msg.params.newName
						}]
					}
				}
			});
			break;
		}
		case 'shutdown':
			record({ shutdown: true });
			send({ jsonrpc: '2.0', id: msg.id, result: null });
			break;
		case 'exit':
			record({ exit: true });
			process.exit(0);
			break;
	}
}
`;
	fs.writeFileSync(scriptPath, src, 'utf8');
	return { scriptPath, logPath };
}

test('LspFrameParser handles split chunks, multi-byte UTF-8, and rejects oversized frames', () => {
	const parser = new LspFrameParser();
	const msg = { jsonrpc: '2.0', id: 1, result: { label: 'café 🚀' } };
	const frame = encodeLspMessage(msg);
	const out1 = parser.push(frame.subarray(0, 12));
	assert.deepEqual(out1, []);
	const out2 = parser.push(frame.subarray(12));
	assert.deepEqual(out2, [msg]);

	assert.throws(() => {
		parser.push(Buffer.from('Content-Length: 999999999\r\n\r\n{}', 'ascii'));
	}, /Invalid LSP Content-Length/);
});

test('resolveWorkspacePath enforces workspace containment against traversal and symlinks', () => {
	const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'lsp-mcp-path-')));
	try {
		const ws = path.join(tmp, 'ws');
		const outside = path.join(tmp, 'secret.txt');
		fs.mkdirSync(path.join(ws, 'src'), { recursive: true });
		fs.writeFileSync(path.join(ws, 'src/a.ts'), 'export const x = 1;\n');
		fs.writeFileSync(outside, 'SECRET');
		fs.symlinkSync(outside, path.join(ws, 'src/escape.ts'));

		const ok = resolveWorkspacePath(ws, 'src/a.ts');
		assert.equal(ok, path.join(ws, 'src/a.ts'));

		assert.throws(() => resolveWorkspacePath(ws, '../secret.txt'), /escapes workspace/);
		assert.throws(() => resolveWorkspacePath(ws, outside), /escapes workspace/);
		assert.throws(() => resolveWorkspacePath(ws, 'src/escape.ts'), /escapes workspace/);
		assert.throws(() => resolveWorkspacePath(ws, ''), /Invalid filePath/);
	} finally {
		fs.rmSync(tmp, { recursive: true, force: true });
	}
});

test('applyLineEdits and applyTextEdits handle multi-edit ordering and reject overlaps', () => {
	const text = 'line1\nline2\nline3\nline4\n';
	const edited = applyLineEdits(text, [
		{ startLine: 2, endLine: 2, newText: 'TWO' },
		{ startLine: 4, endLine: 4, newText: 'FOUR\nFIVE' }
	]);
	assert.equal(edited, 'line1\nTWO\nline3\nFOUR\nFIVE\n');
	assert.throws(
		() =>
			applyLineEdits(text, [
				{ startLine: 1, endLine: 3, newText: 'a' },
				{ startLine: 2, endLine: 4, newText: 'b' }
			]),
		/Overlapping/
	);

	const renamed = applyTextEdits('const foo = foo + 1;\n', [
		{ range: { start: { line: 0, character: 6 }, end: { line: 0, character: 9 } }, newText: 'bar' },
		{ range: { start: { line: 0, character: 12 }, end: { line: 0, character: 15 } }, newText: 'bar' }
	]);
	assert.equal(renamed, 'const bar = bar + 1;\n');
});

test('McpBridge stays lazy on startup, avoids multi-file flood, handles concurrent config flood, and serves all 6 tools', async () => {
	const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'lsp-mcp-e2e-')));
	try {
		const ws = path.join(tmp, 'ws');
		fs.mkdirSync(path.join(ws, 'src'), { recursive: true });
		fs.writeFileSync(
			path.join(ws, 'src/demo.ts'),
			'export function greetUser(name: string) {\n  return `hi ${name}`;\n}\nexport const out = greetUser("world");\n'
		);
		// Create 40 extra .ts files to verify only ONE seed file is opened (zero startup flood).
		for (let i = 0; i < 40; i++) {
			fs.writeFileSync(path.join(ws, `src/extra_${String(i).padStart(2, '0')}.ts`), `export const n${i} = ${i};\n`);
		}
		fs.writeFileSync(path.join(ws, 'src/broken.ts'), 'const BAD_TOKEN = 1;\n');

		const { scriptPath, logPath } = makeMockLspScript(tmp);
		process.env.MOCK_LSP_LOG = logPath;
		process.env.MOCK_LSP_WS = ws;
		process.env.MOCK_LSP_CONFIG_FLOOD = '1';
		delete process.env.MOCK_LSP_SLOW_HOVER;
		delete process.env.MOCK_LSP_MALICIOUS_RENAME;

		const client = new LspClient({
			workspace: ws,
			lsp: process.execPath,
			lspArgs: [scriptPath],
			timeoutMs: 5000
		});
		const bridge = new McpBridge(client);

		try {
			const init = await bridge.handleMessage({
				jsonrpc: '2.0',
				id: 1,
				method: 'initialize',
				params: { protocolVersion: '2025-03-26' }
			});
			assert.equal(init.result.protocolVersion, '2025-03-26');
			const tools = await bridge.handleMessage({ jsonrpc: '2.0', id: 2, method: 'tools/list' });
			assert.equal(tools.result.tools.length, TOOL_DEFINITIONS.length);
			// Lazy startup: zero files opened before first tool call.
			assert.equal(client.openedDocumentCount, 0);

			// Definition seeds at most ONE file even with 42 .ts files in workspace.
			const def = await bridge.handleMessage({
				jsonrpc: '2.0',
				id: 3,
				method: 'tools/call',
				params: { name: 'definition', arguments: { symbolName: 'greetUser' } }
			});
			assert.equal(def.result.isError, undefined);
			assert.match(def.result.content[0].text, /export function greetUser/);
			assert.equal(client.openedDocumentCount, 1);

			// Concurrent diagnostics + hover + references under 60-request workspace/configuration flood.
			const [diag, hov, refs] = await Promise.all([
				bridge.handleMessage({
					jsonrpc: '2.0',
					id: 4,
					method: 'tools/call',
					params: { name: 'diagnostics', arguments: { filePath: 'src/broken.ts', contextLines: true } }
				}),
				bridge.handleMessage({
					jsonrpc: '2.0',
					id: 5,
					method: 'tools/call',
					params: { name: 'hover', arguments: { filePath: 'src/demo.ts', line: 1, column: 17 } }
				}),
				bridge.handleMessage({
					jsonrpc: '2.0',
					id: 6,
					method: 'tools/call',
					params: { name: 'references', arguments: { symbolName: 'greetUser' } }
				})
			]);
			assert.match(diag.result.content[0].text, /ERROR at 1:7: \[mock-ts:2304\] Cannot find name BAD_TOKEN/);
			assert.match(hov.result.content[0].text, /function greetUser/);
			assert.match(refs.result.content[0].text, /src\/demo\.ts:4:14/);

			// edit_file + rename_symbol update disk and sync cleanly.
			const editRes = await bridge.handleMessage({
				jsonrpc: '2.0',
				id: 7,
				method: 'tools/call',
				params: {
					name: 'edit_file',
					arguments: {
						filePath: 'src/broken.ts',
						edits: [{ startLine: 1, endLine: 1, newText: 'export const ok = 1;' }]
					}
				}
			});
			assert.equal(editRes.result.isError, undefined);
			assert.equal(fs.readFileSync(path.join(ws, 'src/broken.ts'), 'utf8'), 'export const ok = 1;\n');

			const renRes = await bridge.handleMessage({
				jsonrpc: '2.0',
				id: 8,
				method: 'tools/call',
				params: {
					name: 'rename_symbol',
					arguments: { filePath: 'src/demo.ts', line: 1, column: 17, newName: 'welcomeUser' }
				}
			});
			assert.equal(renRes.result.isError, undefined);
			assert.match(fs.readFileSync(path.join(ws, 'src/demo.ts'), 'utf8'), /function welcomeUser/);

			// Verify every single workspace/configuration request from the flood was answered cleanly.
			const events = fs
				.readFileSync(logPath, 'utf8')
				.trim()
				.split('\n')
				.map((l) => JSON.parse(l));
			const configReplies = events.filter((e) => e.clientReply !== undefined);
			assert.equal(configReplies.length, 60);
		} finally {
			await client.shutdown();
		}
	} finally {
		delete process.env.MOCK_LSP_LOG;
		delete process.env.MOCK_LSP_WS;
		delete process.env.MOCK_LSP_CONFIG_FLOOD;
		fs.rmSync(tmp, { recursive: true, force: true });
	}
});

test('McpBridge cancels in-flight LSP requests on notifications/cancelled, enforces timeout, rejects out-of-workspace rename, and exits on stdin EOF', async () => {
	const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'lsp-mcp-cancel-')));
	try {
		const ws = path.join(tmp, 'ws');
		const outside = path.join(tmp, 'outside.ts');
		fs.mkdirSync(path.join(ws, 'src'), { recursive: true });
		fs.writeFileSync(path.join(ws, 'src/demo.ts'), 'export function greetUser() {}\n');
		fs.writeFileSync(outside, 'ORIGINAL_OUTSIDE');

		const { scriptPath, logPath } = makeMockLspScript(tmp);
		process.env.MOCK_LSP_LOG = logPath;
		process.env.MOCK_LSP_WS = ws;
		process.env.MOCK_LSP_SLOW_HOVER = '1';
		process.env.MOCK_LSP_MALICIOUS_RENAME = outside;

		const client = new LspClient({
			workspace: ws,
			lsp: process.execPath,
			lspArgs: [scriptPath],
			timeoutMs: 1200
		});
		const bridge = new McpBridge(client);

		try {
			// 1. Explicit cancellation via MCP notifications/cancelled.
			const hoverPromise = bridge.handleMessage({
				jsonrpc: '2.0',
				id: 10,
				method: 'tools/call',
				params: { name: 'hover', arguments: { filePath: 'src/demo.ts', line: 1, column: 1 } }
			});
			setTimeout(() => {
				void bridge.handleMessage({
					jsonrpc: '2.0',
					method: 'notifications/cancelled',
					params: { requestId: 10 }
				});
			}, 100);
			const cancelled = await hoverPromise;
			assert.equal(cancelled.result.isError, true);
			assert.match(cancelled.result.content[0].text, /cancelled/i);

			// 2. Timeout cancels cleanly instead of hanging 300s.
			const timedOut = await bridge.handleMessage({
				jsonrpc: '2.0',
				id: 11,
				method: 'tools/call',
				params: { name: 'hover', arguments: { filePath: 'src/demo.ts', line: 1, column: 1 } }
			});
			assert.equal(timedOut.result.isError, true);
			assert.match(timedOut.result.content[0].text, /timed out/i);

			// 3. Malicious LSP rename targeting outside workspace fails closed before writing.
			const badRename = await bridge.handleMessage({
				jsonrpc: '2.0',
				id: 12,
				method: 'tools/call',
				params: {
					name: 'rename_symbol',
					arguments: { filePath: 'src/demo.ts', line: 1, column: 1, newName: 'hacked' }
				}
			});
			assert.equal(badRename.result.isError, true);
			assert.match(badRename.result.content[0].text, /escapes workspace/);
			assert.equal(fs.readFileSync(outside, 'utf8'), 'ORIGINAL_OUTSIDE');
		} finally {
			await client.shutdown();
		}

		// 4. Full stdio subprocess exits cleanly on stdin EOF.
		const env = { ...process.env, MOCK_LSP_LOG: logPath, MOCK_LSP_WS: ws };
		delete env.MOCK_LSP_SLOW_HOVER;
		delete env.MOCK_LSP_MALICIOUS_RENAME;
		const proc = spawn(
			process.execPath,
			[BRIDGE_PATH, '--workspace', ws, '--lsp', process.execPath, '--', scriptPath],
			{ env, stdio: ['pipe', 'pipe', 'pipe'] }
		);
		let outBuf = '';
		const gotReply = new Promise((resolve) => {
			proc.stdout.setEncoding('utf8');
			proc.stdout.on('data', (chunk) => {
				outBuf += chunk;
				if (outBuf.includes('\n')) resolve(JSON.parse(outBuf.split('\n')[0]));
			});
		});
		proc.stdin.write(
			`${JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2024-11-05' } })}\n`
		);
		const initReply = await gotReply;
		assert.equal(initReply.result.serverInfo.name, 'agentic-org-lsp-mcp');
		proc.stdin.end();
		const exitCode = await new Promise((resolve) => proc.on('exit', (code) => resolve(code)));
		assert.equal(exitCode, 0);
	} finally {
		delete process.env.MOCK_LSP_LOG;
		delete process.env.MOCK_LSP_WS;
		delete process.env.MOCK_LSP_SLOW_HOVER;
		delete process.env.MOCK_LSP_MALICIOUS_RENAME;
		fs.rmSync(tmp, { recursive: true, force: true });
	}
});

test('parseArgs validates flags and fails closed on missing/invalid arguments', () => {
	const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'lsp-mcp-args-')));
	try {
		const parsed = parseArgs(['--workspace', tmp, '--lsp', 'typescript-language-server', '--', '--stdio']);
		assert.equal(parsed.workspace, tmp);
		assert.equal(parsed.lsp, 'typescript-language-server');
		assert.deepEqual(parsed.lspArgs, ['--stdio']);
		assert.throws(() => parseArgs(['--lsp', 'foo']), /Missing required --workspace/);
		assert.throws(() => parseArgs(['--workspace', tmp]), /Missing required --lsp/);
		assert.throws(() => parseArgs(['--workspace', tmp, '--lsp', 'foo', '--timeout-ms', '50']), /--timeout-ms/);
		assert.throws(() => parseArgs(['--workspace', tmp, '--lsp', 'foo', '--unknown']), /Unknown argument/);
	} finally {
		fs.rmSync(tmp, { recursive: true, force: true });
	}
});
