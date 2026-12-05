import { render } from 'svelte/server';
import { expect, it } from 'vitest';
import type { ChatMember } from '../rules';
import { inline } from '../markdown';
import Rich from './Rich.svelte';

const members: ChatMember[] = [{ id: 'm-lead', kind: 'agent', name: 'UI Lead', handle: 'ui-lead' }];

it('CHAT-14 · an office work key is a link to its work page', () => {
	const { body } = render(Rich, { props: { body: 'see T-A293 now', members } });
	expect(body).toMatch(
		/<a[^>]*href="[^"]*\/work\/T-A293"[^>]*data-testid="item-chip"[^>]*>T-A293<\/a>/
	);
});

it('CHAT-14 · refs that are not office task keys are not links', () => {
	const { body } = render(Rich, { props: { body: 'B-52, T-12, R-12, T-A01, T-ABC7', members } });
	expect(body).not.toContain('/work/');
});

it('CHAT-14 · a known handle opens the person panel and an unknown one stays plain', () => {
	const { body } = render(Rich, { props: { body: '@ui-lead and @nobody', members } });
	expect(body).toMatch(/<a[^>]*data-person="m-lead"[^>]*>@ui-lead<\/a>/);
	expect(body).toMatch(/<span[^>]*data-testid="mention">@nobody<\/span>/);
});

it('CHAT-14 · the keys Rich links are exactly the ones the parser marks as work keys', () => {
	const text = 'T-A293 T-AB7 T-12 B-52 R-12 T-IO1 T-A01 T-ABC7 T-A1234567 `T-A5` https://x.io/T-A9';
	const chipped = inline(text).filter((x) => x.t === 'chip');
	const marked = chipped.filter((x) => x.work).map((x) => x.ref);
	const { body } = render(Rich, { props: { body: text, members } });
	const linked = [...body.matchAll(/\/work\/([^"]+)"/g)].map((m) => m[1]);
	expect(linked).toEqual(marked);
	expect(marked).toEqual(['T-A293', 'T-AB7']);
});

it('CHAT-14 · renders ATX headings (#-####), ordered lists, hr and fenced code data-lang safely', () => {
	const md = [
		'# Overview',
		'## Section **Two**',
		'### Status for T-A788',
		'#### Footnote @ui-lead',
		'1. First item',
		'2) Second `code`',
		'---',
		'```ts',
		'const ok = true;',
		'```',
		'```',
		'plain',
		'```'
	].join('\n');
	const html = render(Rich, { props: { body: md, members } }).body.replace(/<!--[\s\S]*?-->/g, '');
	expect(html).toMatch(/<h3[^>]*data-md-heading="1"[^>]*>Overview<\/h3>/);
	expect(html).toMatch(/<h4[^>]*data-md-heading="2"[^>]*>Section <strong[^>]*>Two<\/strong><\/h4>/);
	expect(html).toMatch(/<h5[^>]*data-md-heading="3"[^>]*>Status for <a[^>]*>T-A788<\/a><\/h5>/);
	expect(html).toMatch(/<h6[^>]*data-md-heading="4"[^>]*>Footnote <a[^>]*>@ui-lead<\/a><\/h6>/);
	expect(html).not.toContain('### Status');
	expect(html).toMatch(/<ol[^>]*list-decimal[^>]*><li>First item<\/li><li>Second <code/);
	expect(html).toMatch(/<hr[^>]*border-line-subtle/);
	expect(html).toMatch(/<pre[^>]*data-lang="ts"[^>]*><code>const ok = true;<\/code><\/pre>/);
	expect(html).toMatch(/<pre(?![^>]*data-lang=)[^>]*><code>plain<\/code><\/pre>/);
	expect(html).toMatch(/data-testid="code-block-lang"[^>]*>ts</);
	expect(html).toContain('aria-label="Copy code"');
	expect(html).toContain('aria-live="polite"');
});

it('CHAT-14 · escapes HTML inside headings, ordered lists and code fences', () => {
	const md =
		'### <script>alert(1)</script>\n1. <img src=x onerror=alert(1)>\n```bad"x\n<b>hi</b>\n```';
	const html = render(Rich, { props: { body: md, members } }).body.replace(/<!--[\s\S]*?-->/g, '');
	expect(html).not.toContain('<script>');
	expect(html).not.toContain('<img');
	expect(html).not.toContain('data-lang=');
	expect(html).toContain('&lt;script>alert(1)&lt;/script>');
	expect(html).toContain('&lt;img src=x onerror=alert(1)>');
	expect(html).toContain('&lt;b>hi&lt;/b>');
});
