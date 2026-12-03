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
