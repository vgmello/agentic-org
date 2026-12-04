const documentationFailures = new WeakSet();
const originalFetch = globalThis.fetch;

globalThis.fetch = async (url, options) => {
	const href =
		typeof url === 'string'
			? url
			: url instanceof URL
				? url.href
				: url instanceof Request
					? url.url
					: undefined;
	const isDocumentation = href?.startsWith('https://svelte.dev/docs/');
	function unavailable(cause) {
		const failure = new Error('Svelte documentation unavailable (network or offline)', {
			cause
		});
		documentationFailures.add(failure);
		return failure;
	}
	let response;
	try {
		response = await originalFetch(url, options);
	} catch (error) {
		if (!isDocumentation) throw error;
		if (!(error instanceof TypeError) && !['TimeoutError', 'AbortError'].includes(error?.name))
			throw error;
		throw unavailable(error);
	}
	if (href === 'https://svelte.dev/docs/experimental/sections.json' && !response.ok)
		throw unavailable(new Error(`HTTP ${response.status}`));
	return response;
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
