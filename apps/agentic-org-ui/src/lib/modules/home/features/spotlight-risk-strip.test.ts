import { readFileSync } from 'node:fs';
import { expect, test } from 'vitest';

// The cells are filtered to the facts an item carries, so positions shift; the key must be the
// cell's label (unique across the risk, impact and proof vocabularies), never the index.
test('risk strip keys its cells by label, not by index', () => {
	const source = readFileSync(new URL('./SpotlightRiskStrip.svelte', import.meta.url), 'utf8');
	const key = source.match(/\{#each cells as [^(]*\(([^)]*)\)\}/)?.[1];
	expect(key).toBe('cell.label');
});
