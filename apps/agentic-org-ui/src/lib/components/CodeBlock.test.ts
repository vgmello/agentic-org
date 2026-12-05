import { createRawSnippet } from 'svelte';
import { render } from 'svelte/server';
import { afterEach, describe, expect, it, vi } from 'vitest';
import DocMarkdown from '$lib/modules/docs/components/DocMarkdown.svelte';
import SafeMarkdown from './SafeMarkdown.svelte';
import CodeBlock from './CodeBlock.svelte';
import { createCopyController, writeClipboardText, type CopyFeedbackState } from './code-copy';

describe('CodeBlock', () => {
	afterEach(() => {
		vi.useRealTimers();
		vi.unstubAllGlobals();
	});

	it('renders language badge, data-lang, Copy button, and polite live status when lang is provided', () => {
		const html = render(CodeBlock, {
			props: { code: 'cargo test --lib', lang: 'bash' }
		}).body.replace(/<!--[\s\S]*?-->/g, '');

		expect(html).toContain('data-testid="code-block"');
		expect(html).toMatch(/data-testid="code-block-lang"[^>]*>bash</);
		expect(html).toMatch(/<pre[^>]*data-lang="bash"[^>]*><code>cargo test --lib<\/code><\/pre>/);
		expect(html).toMatch(
			/<button[^>]*type="button"[^>]*aria-label="Copy code"[^>]*data-testid="code-block-copy"/
		);
		expect(html).toMatch(
			/<span[^>]*role="status"[^>]*aria-live="polite"[^>]*data-testid="code-block-status"/
		);
	});

	it('omits language badge and data-lang when lang is absent while keeping Copy button accessible', () => {
		const html = render(CodeBlock, {
			props: { code: 'plain snippet' }
		}).body.replace(/<!--[\s\S]*?-->/g, '');

		expect(html).not.toContain('data-testid="code-block-lang"');
		expect(html).not.toContain('data-lang=');
		expect(html).toMatch(/<pre(?![^>]*data-lang=)[^>]*><code>plain snippet<\/code><\/pre>/);
		expect(html).toContain('aria-label="Copy code"');
	});

	it('escapes HTML inside code text and supports custom highlighted children in SafeMarkdown', () => {
		const raw = render(CodeBlock, {
			props: { code: '<script>alert(1)</script>', lang: 'html' }
		}).body;
		expect(raw).not.toContain('<script>');
		expect(raw).toContain('&lt;script>alert(1)&lt;/script>');

		const highlighted = render(SafeMarkdown, {
			props: {
				body: '```rust\nlet needle = 42;\n```',
				highlighted: createRawSnippet<[string]>(() => ({
					render: () => 'let <mark>needle</mark> = 42;'
				}))
			}
		}).body.replace(/<!--[\s\S]*?-->/g, '');
		expect(highlighted).toContain('data-testid="code-block-copy"');
		expect(highlighted).toContain('data-lang="rust"');
		expect(highlighted).toMatch(/data-testid="code-block-lang"[^>]*>rust</);
		expect(highlighted).toContain('<mark>needle</mark>');
	});

	it('wires CodeBlock with lang badge and Copy button inside DocMarkdown', () => {
		const html = render(DocMarkdown, {
			props: { body: '## Setup\n\n```ts\nconst ok = true;\n```' }
		}).body.replace(/<!--[\s\S]*?-->/g, '');
		expect(html).toContain('data-testid="code-block"');
		expect(html).toContain('data-testid="code-block-copy"');
		expect(html).toMatch(/data-testid="code-block-lang"[^>]*>ts</);
		expect(html).toMatch(/<pre[^>]*data-lang="ts"[^>]*><code>const ok = true;<\/code><\/pre>/);
	});
});

describe('code-copy controller and clipboard helper', () => {
	afterEach(() => {
		vi.useRealTimers();
		vi.unstubAllGlobals();
	});

	it('writes to navigator.clipboard.writeText and resets Copied feedback after 1.5s', async () => {
		vi.useFakeTimers();
		const writeText = vi.fn().mockResolvedValue(undefined);
		vi.stubGlobal('navigator', { clipboard: { writeText } });

		const states: CopyFeedbackState[] = [];
		const controller = createCopyController({
			onChange: (state) => states.push(state)
		});

		await expect(controller.copy('agent-os resume')).resolves.toBe(true);
		expect(writeText).toHaveBeenCalledWith('agent-os resume');
		expect(states).toEqual([{ feedback: 'copied', announcement: 'Copied' }]);

		vi.advanceTimersByTime(1499);
		expect(states).toHaveLength(1);

		vi.advanceTimersByTime(1);
		expect(states).toEqual([
			{ feedback: 'copied', announcement: 'Copied' },
			{ feedback: 'idle', announcement: '' }
		]);

		// Second click alternates trailing NBSP so screen readers re-announce.
		await expect(controller.copy('agent-os resume')).resolves.toBe(true);
		expect(states.at(-1)).toEqual({ feedback: 'copied', announcement: 'Copied\u00A0' });
		controller.dispose();
	});

	it('handles clipboard rejection or missing API without unhandled rejection and cleans up on dispose', async () => {
		vi.useFakeTimers();
		const writeText = vi.fn().mockRejectedValue(new Error('Permission denied'));
		vi.stubGlobal('navigator', { clipboard: { writeText } });

		await expect(writeClipboardText('secret')).resolves.toBe(false);

		const states: CopyFeedbackState[] = [];
		const controller = createCopyController({
			onChange: (state) => states.push(state)
		});

		await expect(controller.copy('fail-me')).resolves.toBe(false);
		expect(states).toEqual([{ feedback: 'failed', announcement: 'Copy failed' }]);

		controller.dispose();
		vi.advanceTimersByTime(2000);
		// Timer cleared on unmount: no post-dispose state transitions.
		expect(states).toHaveLength(1);
	});
});
