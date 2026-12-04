#!/usr/bin/env node
// Zero-dependency stdio MCP <-> LSP bridge (`TASK-452`).
//
// Replaces upstream `mcp-language-server@v0.1.1` and fixes all three production defects:
// 1. Atomic single-write LSP Content-Length framing (no concurrent header/body interleaving).
// 2. Per-request timeouts, MCP `notifications/cancelled` -> LSP `$/cancelRequest`, and clean
//    stdin-EOF / signal shutdown of the child LSP process (no 300s hangs or orphan servers).
// 3. Lazy LSP startup and single-file opening on demand (no 1,048-file TypeScript startup flood).

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const MAX_LSP_FRAME_BYTES = 32 * 1024 * 1024;
const MAX_MCP_LINE_BYTES = 8 * 1024 * 1024;
const DEFAULT_TIMEOUT_MS = 30_000;
const MIN_TIMEOUT_MS = 1_000;
const MAX_TIMEOUT_MS = 120_000;
const MAX_DEFINITION_MATCHES = 5;
const MAX_DEFINITION_LINES = 200;
const MAX_REFERENCE_RESULTS = 100;
const SUPPORTED_MCP_VERSIONS = new Set(['2024-11-05', '2025-03-26', '2025-06-18']);

const LANGUAGE_IDS = new Map([
	['.rs', 'rust'],
	['.ts', 'typescript'],
	['.mts', 'typescript'],
	['.cts', 'typescript'],
	['.tsx', 'typescriptreact'],
	['.js', 'javascript'],
	['.mjs', 'javascript'],
	['.cjs', 'javascript'],
	['.jsx', 'javascriptreact'],
	['.svelte', 'svelte'],
	['.json', 'json'],
	['.css', 'css'],
	['.html', 'html']
]);

const SEVERITY_NAMES = {
	1: 'ERROR',
	2: 'WARNING',
	3: 'INFORMATION',
	4: 'HINT'
};

export const TOOL_DEFINITIONS = [
	{
		name: 'definition',
		description:
			'Read the source code definition of a symbol (function, type, constant, etc.) from the codebase. Returns the complete implementation code where the symbol is defined.',
		inputSchema: {
			type: 'object',
			properties: {
				symbolName: {
					type: 'string',
					description:
						"The name of the symbol whose definition you want to find (e.g. 'mypackage.MyFunction', 'MyType.MyMethod')"
				}
			},
			required: ['symbolName']
		}
	},
	{
		name: 'references',
		description:
			'Find all usages and references of a symbol throughout the codebase. Returns a list of all files and locations where the symbol appears.',
		inputSchema: {
			type: 'object',
			properties: {
				symbolName: {
					type: 'string',
					description:
						"The name of the symbol to search for (e.g. 'mypackage.MyFunction', 'MyType')"
				}
			},
			required: ['symbolName']
		}
	},
	{
		name: 'diagnostics',
		description: 'Get diagnostic information for a specific file from the language server.',
		inputSchema: {
			type: 'object',
			properties: {
				filePath: {
					type: 'string',
					description: 'The path to the file to get diagnostics for'
				},
				contextLines: {
					type: 'boolean',
					default: false,
					description: 'Lines to include around each diagnostic.'
				},
				showLineNumbers: {
					type: 'boolean',
					default: true,
					description: 'If true, adds line numbers to the output'
				}
			},
			required: ['filePath']
		}
	},
	{
		name: 'hover',
		description:
			'Get hover information (type, documentation) for a symbol at the specified position.',
		inputSchema: {
			type: 'object',
			properties: {
				filePath: {
					type: 'string',
					description: 'The path to the file to get hover information for'
				},
				line: {
					type: 'number',
					description: 'The line number where the hover is requested (1-indexed)'
				},
				column: {
					type: 'number',
					description: 'The column number where the hover is requested (1-indexed)'
				}
			},
			required: ['filePath', 'line', 'column']
		}
	},
	{
		name: 'rename_symbol',
		description:
			'Rename a symbol (variable, function, class, etc.) at the specified position and update all references throughout the codebase.',
		inputSchema: {
			type: 'object',
			properties: {
				filePath: {
					type: 'string',
					description: 'The path to the file containing the symbol to rename'
				},
				line: {
					type: 'number',
					description: 'The line number where the symbol is located (1-indexed)'
				},
				column: {
					type: 'number',
					description: 'The column number where the symbol is located (1-indexed)'
				},
				newName: {
					type: 'string',
					description: 'The new name for the symbol'
				}
			},
			required: ['filePath', 'line', 'column', 'newName']
		}
	},
	{
		name: 'edit_file',
		description: 'Apply multiple text edits to a file.',
		inputSchema: {
			type: 'object',
			properties: {
				filePath: {
					type: 'string',
					description: 'Path to the file to edit'
				},
				edits: {
					type: 'array',
					description: 'List of edits to apply',
					items: {
						type: 'object',
						properties: {
							startLine: {
								type: 'number',
								description: 'Start line to replace, inclusive, one-indexed'
							},
							endLine: {
								type: 'number',
								description: 'End line to replace, inclusive, one-indexed'
							},
							newText: {
								type: 'string',
								description:
									'Replacement text. Replace with the new text. Leave blank to remove lines.'
							}
						},
						required: ['startLine', 'endLine']
					}
				}
			},
			required: ['filePath', 'edits']
		}
	}
];

function debugLog(msg) {
	if (process.env.LSP_MCP_DEBUG === '1') {
		process.stderr.write(`[lsp-mcp-bridge] ${msg}\n`);
	}
}

export function parseArgs(argv) {
	let workspace = null;
	let lsp = null;
	let timeoutMs = DEFAULT_TIMEOUT_MS;
	const lspArgs = [];
	for (let i = 0; i < argv.length; i++) {
		const arg = argv[i];
		if (arg === '--') {
			lspArgs.push(...argv.slice(i + 1));
			break;
		}
		if (arg === '--workspace' && i + 1 < argv.length) {
			workspace = argv[++i];
		} else if (arg.startsWith('--workspace=')) {
			workspace = arg.slice('--workspace='.length);
		} else if (arg === '--lsp' && i + 1 < argv.length) {
			lsp = argv[++i];
		} else if (arg.startsWith('--lsp=')) {
			lsp = arg.slice('--lsp='.length);
		} else if (arg === '--timeout-ms' && i + 1 < argv.length) {
			timeoutMs = Number(argv[++i]);
		} else if (arg.startsWith('--timeout-ms=')) {
			timeoutMs = Number(arg.slice('--timeout-ms='.length));
		} else {
			throw new Error(`Unknown argument: ${arg}`);
		}
	}
	if (!workspace || !workspace.trim()) {
		throw new Error('Missing required --workspace <dir>');
	}
	if (!lsp || !lsp.trim()) {
		throw new Error('Missing required --lsp <command>');
	}
	if (!Number.isInteger(timeoutMs) || timeoutMs < MIN_TIMEOUT_MS || timeoutMs > MAX_TIMEOUT_MS) {
		throw new Error(`--timeout-ms must be an integer between ${MIN_TIMEOUT_MS} and ${MAX_TIMEOUT_MS}`);
	}
	const resolvedWorkspace = fs.realpathSync(path.resolve(workspace));
	if (!fs.statSync(resolvedWorkspace).isDirectory()) {
		throw new Error(`Workspace is not a directory: ${resolvedWorkspace}`);
	}
	return { workspace: resolvedWorkspace, lsp, lspArgs, timeoutMs };
}

export function resolveWorkspacePath(workspaceReal, inputPath) {
	if (typeof inputPath !== 'string' || inputPath.length === 0 || inputPath.includes('\0')) {
		throw new Error('Invalid filePath');
	}
	const candidate = path.isAbsolute(inputPath)
		? path.resolve(inputPath)
		: path.resolve(workspaceReal, inputPath);
	const real = fs.realpathSync(candidate);
	if (real !== workspaceReal && !real.startsWith(workspaceReal + path.sep)) {
		throw new Error(`Path escapes workspace: ${inputPath}`);
	}
	return real;
}

export function encodeLspMessage(payload) {
	const body = Buffer.from(JSON.stringify(payload), 'utf8');
	const header = Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, 'ascii');
	return Buffer.concat([header, body]);
}

export class LspFrameParser {
	#buffer = Buffer.alloc(0);

	push(chunk) {
		this.#buffer = this.#buffer.length === 0 ? chunk : Buffer.concat([this.#buffer, chunk]);
		const messages = [];
		while (true) {
			const headerEnd = this.#buffer.indexOf('\r\n\r\n');
			if (headerEnd === -1) {
				if (this.#buffer.length > 16 * 1024) {
					throw new Error('LSP header exceeds 16 KiB limit');
				}
				break;
			}
			const headerText = this.#buffer.subarray(0, headerEnd).toString('ascii');
			let contentLength = null;
			for (const line of headerText.split('\r\n')) {
				const sep = line.indexOf(':');
				if (sep === -1) continue;
				if (line.slice(0, sep).trim().toLowerCase() === 'content-length') {
					contentLength = Number.parseInt(line.slice(sep + 1).trim(), 10);
				}
			}
			if (!Number.isInteger(contentLength) || contentLength < 0 || contentLength > MAX_LSP_FRAME_BYTES) {
				throw new Error(`Invalid LSP Content-Length: ${contentLength}`);
			}
			const bodyStart = headerEnd + 4;
			const frameEnd = bodyStart + contentLength;
			if (this.#buffer.length < frameEnd) {
				break;
			}
			const bodyBytes = this.#buffer.subarray(bodyStart, frameEnd);
			this.#buffer = this.#buffer.subarray(frameEnd);
			messages.push(JSON.parse(bodyBytes.toString('utf8')));
		}
		return messages;
	}
}

function languageIdFor(filePath) {
	return LANGUAGE_IDS.get(path.extname(filePath).toLowerCase()) ?? 'plaintext';
}

function findSingleSeedFile(workspaceReal, lspCmd) {
	const base = path.basename(lspCmd).toLowerCase();
	let exts = ['.ts', '.tsx', '.js', '.jsx'];
	if (base.includes('svelte')) exts = ['.svelte', '.ts', '.js'];
	else if (base.includes('rust')) return null;

	const startDirs = [path.join(workspaceReal, 'src'), workspaceReal];
	const skip = new Set(['node_modules', '.git', 'target', 'dist', 'build', '.svelte-kit']);
	for (const root of startDirs) {
		if (!fs.existsSync(root)) continue;
		const queue = [root];
		let visited = 0;
		while (queue.length > 0 && visited < 200) {
			const dir = queue.shift();
			visited++;
			let entries;
			try {
				entries = fs.readdirSync(dir, { withFileTypes: true });
			} catch {
				continue;
			}
			entries.sort((a, b) => a.name.localeCompare(b.name));
			for (const entry of entries) {
				if (
					entry.isFile() &&
					!entry.name.endsWith('.d.ts') &&
					exts.includes(path.extname(entry.name).toLowerCase())
				) {
					return path.join(dir, entry.name);
				}
			}
			for (const entry of entries) {
				if (entry.isDirectory() && !skip.has(entry.name) && !entry.name.startsWith('.')) {
					queue.push(path.join(dir, entry.name));
				}
			}
		}
	}
	return null;
}

function findCandidateFilesForSymbol(workspaceReal, lspCmd, symbolName, maxFiles = 5) {
	const base = path.basename(lspCmd).toLowerCase();
	if (base.includes('rust')) return [];
	const exts = base.includes('svelte')
		? new Set(['.svelte', '.ts', '.tsx', '.js', '.jsx'])
		: new Set(['.ts', '.tsx', '.mts', '.cts', '.js', '.jsx', '.mjs', '.cjs']);
	const bare = symbolName.split(/[.:]/).filter(Boolean).pop() ?? symbolName;
	if (bare.length < 2) return [];
	const skip = new Set(['node_modules', '.git', 'target', 'dist', 'build', '.svelte-kit']);
	const matches = [];
	const queue = [workspaceReal];
	while (queue.length > 0 && matches.length < maxFiles) {
		const dir = queue.shift();
		let entries;
		try {
			entries = fs.readdirSync(dir, { withFileTypes: true });
		} catch {
			continue;
		}
		entries.sort((a, b) => a.name.localeCompare(b.name));
		for (const entry of entries) {
			const full = path.join(dir, entry.name);
			if (entry.isDirectory()) {
				if (!skip.has(entry.name) && !entry.name.startsWith('.')) {
					queue.push(full);
				}
				continue;
			}
			if (
				!entry.isFile() ||
				entry.name.endsWith('.d.ts') ||
				!exts.has(path.extname(entry.name).toLowerCase())
			) {
				continue;
			}
			try {
				const st = fs.statSync(full);
				if (st.size > 1024 * 1024) continue;
				const content = fs.readFileSync(full, 'utf8');
				if (content.includes(bare)) {
					matches.push(full);
					if (matches.length >= maxFiles) break;
				}
			} catch {
				// Ignore unreadable files.
			}
		}
	}
	return matches;
}

export class LspClient {
	#workspace;
	#lsp;
	#lspArgs;
	#defaultTimeoutMs;
	#child = null;
	#parser = new LspFrameParser();
	#nextId = 1;
	#pending = new Map();
	#openDocs = new Map();
	#diagnostics = new Map();
	#diagSeq = new Map();
	#diagWaiters = new Map();
	#capabilities = {};
	#initPromise = null;
	#closed = false;

	constructor({ workspace, lsp, lspArgs = [], timeoutMs = DEFAULT_TIMEOUT_MS }) {
		this.#workspace = workspace;
		this.#lsp = lsp;
		this.#lspArgs = lspArgs;
		this.#defaultTimeoutMs = timeoutMs;
	}

	get workspace() {
		return this.#workspace;
	}

	get capabilities() {
		return this.#capabilities;
	}

	get openedDocumentCount() {
		return this.#openDocs.size;
	}

	async ensureStarted(signal) {
		if (this.#closed) {
			throw new Error('LSP client is shut down');
		}
		if (!this.#initPromise) {
			this.#initPromise = this.#startAndInitialize().catch((err) => {
				this.#initPromise = null;
				this.#killChild();
				throw err;
			});
		}
		if (!signal) {
			return this.#initPromise;
		}
		return new Promise((resolve, reject) => {
			if (signal.aborted) {
				reject(new Error('Request cancelled'));
				return;
			}
			const onAbort = () => reject(new Error('Request cancelled'));
			signal.addEventListener('abort', onAbort, { once: true });
			this.#initPromise.then(
				(val) => {
					signal.removeEventListener('abort', onAbort);
					resolve(val);
				},
				(err) => {
					signal.removeEventListener('abort', onAbort);
					reject(err);
				}
			);
		});
	}

	async #startAndInitialize() {
		const child = spawn(this.#lsp, this.#lspArgs, {
			cwd: this.#workspace,
			stdio: ['pipe', 'pipe', 'pipe'],
			shell: false
		});
		this.#child = child;
		this.#parser = new LspFrameParser();
		this.#openDocs.clear();
		this.#diagnostics.clear();
		this.#diagSeq.clear();

		child.stdin.on('error', (err) => {
			debugLog(`LSP stdin error: ${err.message}`);
		});

		child.stdout.on('data', (chunk) => {
			try {
				for (const msg of this.#parser.push(chunk)) {
					this.#handleIncoming(msg);
				}
			} catch (err) {
				debugLog(`LSP parse error: ${err.message}`);
				this.#failAllPending(err);
				this.#killChild();
			}
		});
		child.stderr.on('data', (chunk) => {
			debugLog(`LSP stderr: ${chunk.toString('utf8').trimEnd()}`);
		});
		child.on('error', (err) => {
			this.#failAllPending(new Error(`LSP process error: ${err.message}`));
			this.#child = null;
			this.#initPromise = null;
		});
		child.on('exit', (code, sig) => {
			this.#failAllPending(new Error(`LSP process exited (code=${code}, signal=${sig})`));
			this.#child = null;
			this.#initPromise = null;
		});

		const rootUri = pathToFileURL(this.#workspace).href;
		const initResult = await this.#sendRequest(
			'initialize',
			{
				processId: process.pid,
				rootUri,
				workspaceFolders: [{ uri: rootUri, name: path.basename(this.#workspace) }],
				capabilities: {
					workspace: {
						configuration: true,
						workspaceFolders: true,
						symbol: { dynamicRegistration: false }
					},
					textDocument: {
						synchronization: { dynamicRegistration: false, didSave: true },
						hover: { contentFormat: ['markdown', 'plaintext'] },
						definition: { linkSupport: true },
						references: { dynamicRegistration: false },
						rename: { prepareSupport: false },
						publishDiagnostics: { relatedInformation: true },
						diagnostic: { dynamicRegistration: false }
					},
					window: { workDoneProgress: true }
				}
			},
			{ timeoutMs: this.#defaultTimeoutMs }
		);
		this.#capabilities = initResult?.capabilities ?? {};
		this.#sendRaw({ jsonrpc: '2.0', method: 'initialized', params: {} });
	}

	#sendRaw(msg) {
		if (!this.#child || !this.#child.stdin || this.#child.stdin.destroyed) {
			throw new Error('LSP stdin is not writable');
		}
		this.#child.stdin.write(encodeLspMessage(msg));
	}

	#handleIncoming(msg) {
		// Response to a client request
		if (msg.id !== undefined && msg.method === undefined) {
			const entry = this.#pending.get(msg.id);
			if (!entry) return;
			this.#pending.delete(msg.id);
			clearTimeout(entry.timer);
			if (entry.onAbort) {
				entry.signal?.removeEventListener('abort', entry.onAbort);
			}
			if (msg.error) {
				entry.reject(new Error(`LSP error ${msg.error.code}: ${msg.error.message}`));
			} else {
				entry.resolve(msg.result);
			}
			return;
		}
		// Server-to-client request
		if (msg.id !== undefined && msg.method !== undefined) {
			let result = null;
			if (msg.method === 'workspace/configuration') {
				const count = Array.isArray(msg.params?.items) ? msg.params.items.length : 0;
				result = Array.from({ length: count }, () => ({}));
			} else if (msg.method === 'workspace/applyEdit') {
				result = { applied: false, failureReason: 'Read-only server applyEdit handler' };
			}
			try {
				this.#sendRaw({ jsonrpc: '2.0', id: msg.id, result });
			} catch {
				// Child closed before reply; ignore.
			}
			return;
		}
		// Server notification
		if (msg.method === 'textDocument/publishDiagnostics' && msg.params?.uri) {
			const uri = msg.params.uri;
			const version = msg.params.version ?? null;
			const items = Array.isArray(msg.params.diagnostics) ? msg.params.diagnostics : [];
			const seq = (this.#diagSeq.get(uri) ?? 0) + 1;
			this.#diagSeq.set(uri, seq);
			this.#diagnostics.set(uri, { version, items, at: Date.now(), seq });
			const waiters = this.#diagWaiters.get(uri);
			if (waiters) {
				this.#diagWaiters.delete(uri);
				for (const fn of waiters) fn(items);
			}
		}
	}

	#failAllPending(err) {
		for (const [, entry] of this.#pending) {
			clearTimeout(entry.timer);
			if (entry.onAbort) {
				entry.signal?.removeEventListener('abort', entry.onAbort);
			}
			entry.reject(err);
		}
		this.#pending.clear();
		for (const [, waiters] of this.#diagWaiters) {
			for (const fn of waiters) fn(null);
		}
		this.#diagWaiters.clear();
	}

	#sendRequest(method, params, { timeoutMs = this.#defaultTimeoutMs, signal } = {}) {
		const id = this.#nextId++;
		return new Promise((resolve, reject) => {
			if (signal?.aborted) {
				reject(new Error('Request cancelled'));
				return;
			}
			const cancel = (reason) => {
				if (!this.#pending.has(id)) return;
				this.#pending.delete(id);
				clearTimeout(entry.timer);
				if (entry.onAbort) {
					signal?.removeEventListener('abort', entry.onAbort);
				}
				try {
					this.#sendRaw({ jsonrpc: '2.0', method: '$/cancelRequest', params: { id } });
				} catch {
					// Ignore cancellation write failure if child already exited.
				}
				reject(new Error(reason));
			};
			const onAbort = signal ? () => cancel(`LSP request cancelled: ${method}`) : null;
			const timer = setTimeout(
				() => cancel(`LSP request timed out after ${timeoutMs}ms: ${method}`),
				timeoutMs
			);
			const entry = { resolve, reject, timer, signal, onAbort };
			this.#pending.set(id, entry);
			if (onAbort) {
				signal.addEventListener('abort', onAbort, { once: true });
			}
			try {
				this.#sendRaw({ jsonrpc: '2.0', id, method, params });
			} catch (err) {
				this.#pending.delete(id);
				clearTimeout(timer);
				if (onAbort) signal.removeEventListener('abort', onAbort);
				reject(err);
			}
		});
	}

	async request(method, params, options = {}) {
		await this.ensureStarted(options.signal);
		return this.#sendRequest(method, params, options);
	}

	async ensureDocumentOpen(realPath, signal) {
		await this.ensureStarted(signal);
		const uri = pathToFileURL(realPath).href;
		const text = fs.readFileSync(realPath, 'utf8');
		const existing = this.#openDocs.get(uri);
		if (!existing) {
			this.#openDocs.set(uri, { version: 1, text });
			this.#sendRaw({
				jsonrpc: '2.0',
				method: 'textDocument/didOpen',
				params: {
					textDocument: {
						uri,
						languageId: languageIdFor(realPath),
						version: 1,
						text
					}
				}
			});
			return { uri, text, changed: true };
		}
		if (existing.text !== text) {
			const version = existing.version + 1;
			this.#openDocs.set(uri, { version, text });
			this.#sendRaw({
				jsonrpc: '2.0',
				method: 'textDocument/didChange',
				params: {
					textDocument: { uri, version },
					contentChanges: [{ text }]
				}
			});
			return { uri, text, changed: true };
		}
		return { uri, text, changed: false };
	}

	async ensureProjectSeeded(signal) {
		await this.ensureStarted(signal);
		if (this.#openDocs.size > 0) return;
		const seed = findSingleSeedFile(this.#workspace, this.#lsp);
		if (seed) {
			const { uri } = await this.ensureDocumentOpen(seed, signal);
			await this.#waitForDiagnostics(uri, Math.min(2500, this.#defaultTimeoutMs), signal);
		}
	}

	async openCandidatesForSymbol(symbolName, signal) {
		await this.ensureStarted(signal);
		const candidates = findCandidateFilesForSymbol(this.#workspace, this.#lsp, symbolName, 5);
		let openedAny = false;
		for (const filePath of candidates) {
			const { changed } = await this.ensureDocumentOpen(filePath, signal);
			if (changed) openedAny = true;
		}
		return openedAny;
	}

	#waitForDiagnostics(uri, waitMs, signal) {
		return new Promise((resolve) => {
			let settled = false;
			const finish = (val) => {
				if (settled) return;
				settled = true;
				clearTimeout(timer);
				signal?.removeEventListener('abort', onAbort);
				resolve(val ?? this.#diagnostics.get(uri)?.items ?? []);
			};
			const onAbort = () => finish([]);
			const timer = setTimeout(() => finish(null), waitMs);
			signal?.addEventListener('abort', onAbort, { once: true });
			const list = this.#diagWaiters.get(uri) ?? [];
			list.push(finish);
			this.#diagWaiters.set(uri, list);
		});
	}

	async getDiagnostics(realPath, signal) {
		const uriForSeq = pathToFileURL(realPath).href;
		const seqBefore = this.#diagSeq.get(uriForSeq) ?? 0;
		const { uri, text, changed } = await this.ensureDocumentOpen(realPath, signal);
		if (this.#capabilities?.diagnosticProvider) {
			try {
				const pull = await this.request(
					'textDocument/diagnostic',
					{ textDocument: { uri } },
					{ timeoutMs: Math.min(12_000, this.#defaultTimeoutMs), signal }
				);
				if (pull && Array.isArray(pull.items)) {
					return { uri, text, items: pull.items };
				}
			} catch (err) {
				debugLog(`Pull diagnostics fallback for ${uri}: ${err.message}`);
			}
		}
		const current = this.#diagnostics.get(uri);
		if ((!changed && current) || (current && current.seq > seqBefore)) {
			return { uri, text, items: current.items };
		}
		const items = await this.#waitForDiagnostics(
			uri,
			Math.min(2500, this.#defaultTimeoutMs),
			signal
		);
		return { uri, text, items };
	}

	#killChild() {
		const child = this.#child;
		this.#child = null;
		if (!child || child.killed) return;
		try {
			child.kill('SIGTERM');
		} catch {
			return;
		}
		setTimeout(() => {
			if (child.exitCode === null && !child.killed) {
				try {
					child.kill('SIGKILL');
				} catch {
					// Already exited.
				}
			}
		}, 400).unref();
	}

	async shutdown() {
		if (this.#closed) return;
		this.#closed = true;
		const child = this.#child;
		if (!child) return;
		try {
			await this.#sendRequest('shutdown', null, { timeoutMs: 400 });
			this.#sendRaw({ jsonrpc: '2.0', method: 'exit', params: null });
		} catch {
			// Best-effort graceful shutdown before SIGTERM.
		}
		this.#failAllPending(new Error('LSP client shut down'));
		this.#killChild();
	}
}

export function applyLineEdits(originalText, edits) {
	if (!Array.isArray(edits) || edits.length === 0) {
		throw new Error('edits must be a non-empty array');
	}
	const hasTrailingNewline = originalText.endsWith('\n');
	const lines = originalText.length === 0 ? [] : originalText.split('\n');
	if (hasTrailingNewline) lines.pop();

	const validated = edits.map((edit) => {
		const start = edit?.startLine;
		const end = edit?.endLine;
		if (!Number.isInteger(start) || !Number.isInteger(end) || start < 1 || end < start) {
			throw new Error(`Invalid edit line range: startLine=${start}, endLine=${end}`);
		}
		if (start > lines.length + 1 || end > Math.max(lines.length, 1)) {
			throw new Error(`Edit range ${start}-${end} exceeds file length (${lines.length} lines)`);
		}
		return {
			start,
			end,
			newText: typeof edit.newText === 'string' ? edit.newText : ''
		};
	});
	validated.sort((a, b) => b.start - a.start);
	for (let i = 1; i < validated.length; i++) {
		if (validated[i].end >= validated[i - 1].start) {
			throw new Error('Overlapping edit line ranges are not allowed');
		}
	}
	for (const edit of validated) {
		const replacement = edit.newText === '' ? [] : edit.newText.split('\n');
		lines.splice(edit.start - 1, edit.end - edit.start + 1, ...replacement);
	}
	if (lines.length === 0) return '';
	return lines.join('\n') + (hasTrailingNewline ? '\n' : '');
}

function positionToOffset(text, pos) {
	let line = 0;
	let idx = 0;
	while (line < pos.line && idx < text.length) {
		const nl = text.indexOf('\n', idx);
		if (nl === -1) return text.length;
		idx = nl + 1;
		line++;
	}
	return Math.min(text.length, idx + Math.max(0, pos.character));
}

export function applyTextEdits(text, textEdits) {
	const mapped = textEdits.map((e) => ({
		start: positionToOffset(text, e.range.start),
		end: positionToOffset(text, e.range.end),
		newText: e.newText ?? ''
	}));
	mapped.sort((a, b) => b.start - a.start || b.end - a.end);
	let out = text;
	for (const e of mapped) {
		out = out.slice(0, e.start) + e.newText + out.slice(e.end);
	}
	return out;
}

function formatHoverContents(contents) {
	if (!contents) return '';
	if (typeof contents === 'string') return contents;
	if (Array.isArray(contents)) {
		return contents.map(formatHoverContents).filter(Boolean).join('\n\n');
	}
	if (typeof contents === 'object') {
		if (typeof contents.value === 'string') {
			return contents.language ? `\`\`\`${contents.language}\n${contents.value}\n\`\`\`` : contents.value;
		}
	}
	return '';
}

function symbolMatches(sym, query) {
	const name = sym?.name ?? '';
	const container = sym?.containerName ?? '';
	const qualified = container ? `${container}.${name}` : name;
	return name === query || qualified === query || qualified.endsWith(`.${query}`) || name.endsWith(`::${query}`);
}

function locationFromSymbol(sym) {
	if (sym?.location?.uri) return sym.location;
	if (sym?.uri && sym?.range) return { uri: sym.uri, range: sym.range };
	return null;
}

async function queryWorkspaceSymbols(client, symbolName, signal) {
	if (client.openedDocumentCount === 0) {
		const openedCandidates = await client.openCandidatesForSymbol(symbolName, signal);
		if (!openedCandidates) {
			await client.ensureProjectSeeded(signal);
		}
	}
	let symbols = await client.request('workspace/symbol', { query: symbolName }, { signal });
	if (!Array.isArray(symbols) || symbols.length === 0) {
		const openedMore = await client.openCandidatesForSymbol(symbolName, signal);
		if (openedMore) {
			symbols = await client.request('workspace/symbol', { query: symbolName }, { signal });
		}
	}
	return Array.isArray(symbols) ? symbols : [];
}

function formatSnippet(realPath, range, workspaceReal) {
	const rel = path.relative(workspaceReal, realPath);
	const lines = fs.readFileSync(realPath, 'utf8').split('\n');
	const startLine = Math.max(0, range.start.line);
	const endLine = Math.min(
		lines.length - 1,
		Math.max(startLine, Math.min(range.end.line, startLine + MAX_DEFINITION_LINES - 1))
	);
	const body = [];
	for (let i = startLine; i <= endLine; i++) {
		body.push(`${i + 1}: ${lines[i]}`);
	}
	return `--- ${rel}:${startLine + 1}-${endLine + 1} ---\n${body.join('\n')}`;
}

export class McpBridge {
	#client;
	#inFlight = new Map();

	constructor(client) {
		this.#client = client;
	}

	async handleMessage(msg) {
		if (!msg || msg.jsonrpc !== '2.0') {
			return this.#error(msg?.id ?? null, -32600, 'Invalid Request');
		}
		// Notification (no id)
		if (msg.id === undefined) {
			if (msg.method === 'notifications/cancelled' && msg.params?.requestId !== undefined) {
				const controller = this.#inFlight.get(msg.params.requestId);
				if (controller) controller.abort();
			}
			return null;
		}
		switch (msg.method) {
			case 'initialize': {
				const requested = msg.params?.protocolVersion;
				const protocolVersion = SUPPORTED_MCP_VERSIONS.has(requested) ? requested : '2024-11-05';
				return {
					jsonrpc: '2.0',
					id: msg.id,
					result: {
						protocolVersion,
						capabilities: { tools: {} },
						serverInfo: { name: 'agentic-org-lsp-mcp', version: '1.0.0' }
					}
				};
			}
			case 'ping':
				return { jsonrpc: '2.0', id: msg.id, result: {} };
			case 'tools/list':
				return { jsonrpc: '2.0', id: msg.id, result: { tools: TOOL_DEFINITIONS } };
			case 'tools/call':
				return this.#handleToolCall(msg.id, msg.params ?? {});
			default:
				return this.#error(msg.id, -32601, `Method not found: ${msg.method}`);
		}
	}

	#error(id, code, message) {
		return { jsonrpc: '2.0', id, error: { code, message } };
	}

	#toolOk(id, text) {
		return {
			jsonrpc: '2.0',
			id,
			result: { content: [{ type: 'text', text }] }
		};
	}

	#toolErr(id, message) {
		return {
			jsonrpc: '2.0',
			id,
			result: { isError: true, content: [{ type: 'text', text: message }] }
		};
	}

	async #handleToolCall(id, params) {
		const controller = new AbortController();
		this.#inFlight.set(id, controller);
		try {
			const name = params.name;
			const args = params.arguments ?? {};
			const text = await this.#dispatchTool(name, args, controller.signal);
			return this.#toolOk(id, text);
		} catch (err) {
			return this.#toolErr(id, err instanceof Error ? err.message : String(err));
		} finally {
			this.#inFlight.delete(id);
		}
	}

	async #dispatchTool(name, args, signal) {
		switch (name) {
			case 'definition':
				return this.#toolDefinition(args, signal);
			case 'references':
				return this.#toolReferences(args, signal);
			case 'diagnostics':
				return this.#toolDiagnostics(args, signal);
			case 'hover':
				return this.#toolHover(args, signal);
			case 'rename_symbol':
				return this.#toolRename(args, signal);
			case 'edit_file':
				return this.#toolEditFile(args, signal);
			default:
				throw new Error(`Unknown tool: ${name}`);
		}
	}

	async #toolDefinition(args, signal) {
		const symbolName = args.symbolName;
		if (typeof symbolName !== 'string' || !symbolName.trim()) {
			throw new Error('symbolName is required');
		}
		const symbols = await queryWorkspaceSymbols(this.#client, symbolName.trim(), signal);
		const exact = symbols.filter((s) => symbolMatches(s, symbolName.trim()));
		const chosen = (exact.length > 0 ? exact : symbols).slice(0, MAX_DEFINITION_MATCHES);
		if (chosen.length === 0) {
			return `No definition found for symbol '${symbolName}'.`;
		}
		const blocks = [];
		for (const sym of chosen) {
			const loc = locationFromSymbol(sym);
			if (!loc?.uri) continue;
			try {
				const realPath = resolveWorkspacePath(this.#client.workspace, fileURLToPath(loc.uri));
				blocks.push(formatSnippet(realPath, loc.range, this.#client.workspace));
			} catch {
				// Skip definitions outside workspace.
			}
		}
		return blocks.length > 0
			? blocks.join('\n\n')
			: `No workspace definition found for symbol '${symbolName}'.`;
	}

	async #toolReferences(args, signal) {
		const symbolName = args.symbolName;
		if (typeof symbolName !== 'string' || !symbolName.trim()) {
			throw new Error('symbolName is required');
		}
		const symbols = await queryWorkspaceSymbols(this.#client, symbolName.trim(), signal);
		const exact = symbols.filter((s) => symbolMatches(s, symbolName.trim()));
		const target = (exact.length > 0 ? exact : symbols)[0];
		const loc = locationFromSymbol(target);
		if (!loc?.uri) {
			return `No symbol '${symbolName}' found in workspace.`;
		}
		const targetPath = resolveWorkspacePath(this.#client.workspace, fileURLToPath(loc.uri));
		await this.#client.ensureDocumentOpen(targetPath, signal);
		const refs = await this.#client.request(
			'textDocument/references',
			{
				textDocument: { uri: pathToFileURL(targetPath).href },
				position: loc.range.start,
				context: { includeDeclaration: true }
			},
			{ signal }
		);
		if (!Array.isArray(refs) || refs.length === 0) {
			return `No references found for '${symbolName}'.`;
		}
		const lines = [];
		for (const ref of refs.slice(0, MAX_REFERENCE_RESULTS)) {
			if (!ref?.uri || !ref?.range) continue;
			let realPath;
			try {
				realPath = resolveWorkspacePath(this.#client.workspace, fileURLToPath(ref.uri));
			} catch {
				continue;
			}
			const rel = path.relative(this.#client.workspace, realPath);
			const fileLines = fs.readFileSync(realPath, 'utf8').split('\n');
			const lineNum = ref.range.start.line;
			const colNum = ref.range.start.character + 1;
			const preview = (fileLines[lineNum] ?? '').trim();
			lines.push(`${rel}:${lineNum + 1}:${colNum}: ${preview}`);
		}
		if (refs.length > MAX_REFERENCE_RESULTS) {
			lines.push(`... truncated (${refs.length - MAX_REFERENCE_RESULTS} more references)`);
		}
		return lines.length > 0 ? lines.join('\n') : `No workspace references found for '${symbolName}'.`;
	}

	async #toolDiagnostics(args, signal) {
		const realPath = resolveWorkspacePath(this.#client.workspace, args.filePath);
		const { text, items } = await this.#client.getDiagnostics(realPath, signal);
		if (items.length === 0) {
			return 'No diagnostics found.';
		}
		const showLineNumbers = args.showLineNumbers !== false;
		const contextLines = args.contextLines === true;
		const fileLines = text.split('\n');
		return items
			.map((d) => {
				const sev = SEVERITY_NAMES[d.severity] ?? 'INFO';
				const line = (d.range?.start?.line ?? 0) + 1;
				const col = (d.range?.start?.character ?? 0) + 1;
				const src = d.source ? `[${d.source}${d.code !== undefined ? `:${d.code}` : ''}] ` : '';
				let entry = `${sev} at ${line}:${col}: ${src}${d.message}`;
				if (contextLines) {
					const start = Math.max(0, line - 2);
					const end = Math.min(fileLines.length - 1, line);
					const ctx = [];
					for (let i = start; i <= end; i++) {
						ctx.push(showLineNumbers ? `  ${i + 1}: ${fileLines[i]}` : `  ${fileLines[i]}`);
					}
					entry += `\n${ctx.join('\n')}`;
				}
				return entry;
			})
			.join('\n');
	}

	async #toolHover(args, signal) {
		const realPath = resolveWorkspacePath(this.#client.workspace, args.filePath);
		const line = args.line;
		const column = args.column;
		if (!Number.isInteger(line) || line < 1 || !Number.isInteger(column) || column < 1) {
			throw new Error('line and column must be 1-indexed positive integers');
		}
		const { uri } = await this.#client.ensureDocumentOpen(realPath, signal);
		const result = await this.#client.request(
			'textDocument/hover',
			{
				textDocument: { uri },
				position: { line: line - 1, character: column - 1 }
			},
			{ signal }
		);
		const formatted = formatHoverContents(result?.contents).trim();
		return formatted || 'No hover information available at this position.';
	}

	async #toolRename(args, signal) {
		const realPath = resolveWorkspacePath(this.#client.workspace, args.filePath);
		const { line, column, newName } = args;
		if (!Number.isInteger(line) || line < 1 || !Number.isInteger(column) || column < 1) {
			throw new Error('line and column must be 1-indexed positive integers');
		}
		if (typeof newName !== 'string' || !newName.trim()) {
			throw new Error('newName is required');
		}
		const { uri } = await this.#client.ensureDocumentOpen(realPath, signal);
		const edit = await this.#client.request(
			'textDocument/rename',
			{
				textDocument: { uri },
				position: { line: line - 1, character: column - 1 },
				newName: newName.trim()
			},
			{ signal }
		);
		if (!edit) {
			return 'Rename produced no workspace edits.';
		}
		const fileEdits = new Map();
		if (edit.changes && typeof edit.changes === 'object') {
			for (const [docUri, list] of Object.entries(edit.changes)) {
				fileEdits.set(docUri, list);
			}
		}
		if (Array.isArray(edit.documentChanges)) {
			for (const change of edit.documentChanges) {
				if (change?.textDocument?.uri && Array.isArray(change.edits)) {
					const existing = fileEdits.get(change.textDocument.uri) ?? [];
					fileEdits.set(change.textDocument.uri, existing.concat(change.edits));
				}
			}
		}
		const validatedFiles = [];
		for (const [docUri, list] of fileEdits) {
			const targetPath = resolveWorkspacePath(this.#client.workspace, fileURLToPath(docUri));
			validatedFiles.push({ targetPath, list });
		}
		let totalEdits = 0;
		for (const { targetPath, list } of validatedFiles) {
			const current = fs.readFileSync(targetPath, 'utf8');
			const updated = applyTextEdits(current, list);
			fs.writeFileSync(targetPath, updated, 'utf8');
			await this.#client.ensureDocumentOpen(targetPath, signal);
			totalEdits += list.length;
		}
		return `Renamed symbol across ${validatedFiles.length} file(s) (${totalEdits} edit(s)).`;
	}

	async #toolEditFile(args, signal) {
		const realPath = resolveWorkspacePath(this.#client.workspace, args.filePath);
		const current = fs.readFileSync(realPath, 'utf8');
		const updated = applyLineEdits(current, args.edits);
		fs.writeFileSync(realPath, updated, 'utf8');
		await this.#client.ensureDocumentOpen(realPath, signal);
		const rel = path.relative(this.#client.workspace, realPath);
		return `Applied ${args.edits.length} edit(s) to ${rel}.`;
	}
}

export function runStdioServer(config) {
	const client = new LspClient(config);
	const bridge = new McpBridge(client);

	let shuttingDown = false;
	const shutdown = async () => {
		if (shuttingDown) return;
		shuttingDown = true;
		await client.shutdown();
		process.exit(0);
	};

	process.on('SIGTERM', () => void shutdown());
	process.on('SIGINT', () => void shutdown());

	let lineBuffer = '';
	process.stdin.setEncoding('utf8');
	process.stdin.on('data', (chunk) => {
		lineBuffer += chunk;
		if (Buffer.byteLength(lineBuffer, 'utf8') > MAX_MCP_LINE_BYTES) {
			process.stderr.write('[lsp-mcp-bridge] MCP input line exceeds limit\n');
			void shutdown();
			return;
		}
		let idx;
		while ((idx = lineBuffer.indexOf('\n')) !== -1) {
			const rawLine = lineBuffer.slice(0, idx).replace(/\r$/, '');
			lineBuffer = lineBuffer.slice(idx + 1);
			if (!rawLine.trim()) continue;
			let msg;
			try {
				msg = JSON.parse(rawLine);
			} catch {
				process.stdout.write(
					`${JSON.stringify({ jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } })}\n`
				);
				continue;
			}
			void bridge.handleMessage(msg).then((reply) => {
				if (reply !== null && !shuttingDown) {
					process.stdout.write(`${JSON.stringify(reply)}\n`);
				}
			});
		}
	});
	process.stdin.on('end', () => void shutdown());
	process.stdin.on('close', () => void shutdown());
}

const isEntrypoint =
	process.argv[1] &&
	(() => {
		try {
			return fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url));
		} catch {
			return false;
		}
	})();

if (isEntrypoint) {
	try {
		const config = parseArgs(process.argv.slice(2));
		runStdioServer(config);
	} catch (err) {
		process.stderr.write(`[lsp-mcp-bridge] ${err instanceof Error ? err.message : String(err)}\n`);
		process.exit(2);
	}
}
