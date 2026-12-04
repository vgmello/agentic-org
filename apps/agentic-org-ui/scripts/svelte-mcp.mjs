const documentationFailures = new WeakSet();
const originalFetch = globalThis.fetch;

globalThis.fetch = async (url, options) => {
	try {
		return await originalFetch(url, options);
	} catch (error) {
		if (typeof url !== 'string' || !url.startsWith('https://svelte.dev/docs/')) throw error;
		if (!(error instanceof TypeError) && error?.name !== 'TimeoutError') throw error;
		const failure = new Error('Svelte documentation unavailable (network or offline)', {
			cause: error
		});
		documentationFailures.add(failure);
		throw failure;
	}
};

// Upstream 0.1.30 starts its documentation resource prefetch without awaiting it.
process.on('unhandledRejection', (error) => {
	if (!documentationFailures.has(error)) throw error;
	if (process.argv[2] === 'list-sections' || process.argv[2] === 'get-documentation') {
		if (process.exitCode !== 1) console.error(error.message);
		process.exitCode = 1;
	}
});

await import('../node_modules/@sveltejs/mcp/dist/index.mjs');
