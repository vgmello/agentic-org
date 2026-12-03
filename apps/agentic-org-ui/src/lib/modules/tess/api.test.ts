import { describe, expect, it, vi } from 'vitest';
import { createHttpTessApi, splitCanonicalRefSegments, type TessSessionTransport } from './api';
import { parseTessSseEvent } from './tess-wire';
import type { TessStreamEvent } from './types';

function sseStream(chunks: string[]): ReadableStream<Uint8Array> {
	const enc = new TextEncoder();
	return new ReadableStream({
		start(controller) {
			for (const chunk of chunks) controller.enqueue(enc.encode(chunk));
			controller.close();
		}
	});
}

// Payloads below are the `data:` objects `format_turn_sse` builds
// (apps/agentic-org-web/src/api/tess_routes/stream.rs:354-414) from the serde types in
// crates/org-proto/src/tess.rs; optional `None` fields are omitted (`skip_serializing_if`).

const SUGGESTION_VIEW = {
	id: 'sug-1',
	status: 'pending',
	command: 'project create',
	call: 'project.create',
	input: { name: 'iOS App', office: 'hq', budget_cents: 5000 },
	summary: 'Create project iOS App',
	rationale: 'You asked for an iOS project.',
	expected_revision: 4,
	created_by_member_id: 'tess-1',
	for_caller_id: 'owner-1',
	preflight_ok: true,
	created_at: '2026-12-03T10:00:00Z',
	expires_at: '2026-12-03T10:15:00Z'
};

const UI_BLOCK = {
	title: 'Where things stand',
	entity_links: [
		{ kind: 'project', id: 'p-2', key: 'P-2', label: 'iOS App', route: '/projects/p-2' }
	],
	metrics: [{ label: 'Open tasks', value: '12', tone: 'warn', unit: 'tasks' }],
	navigation: [
		{ label: 'Open work', route: '/work', entity_kind: 'task', entity_id: 'T-A1' },
		{ label: 'Phish', route: 'https://evil.example/x' }
	],
	follow_ups: [
		{ label: 'One', prompt: 'Show blocked tasks' },
		{ label: 'Two', prompt: 'Check budget' },
		{ label: 'Three', prompt: 'Who is idle?' },
		{ label: 'Four', prompt: 'Dropped: over the limit of 3' }
	]
};

describe('Tess SSE decoders match the live wire', () => {
	it('turn.done carries outcome + follow_ups and the old turn.completed name is ignored', () => {
		expect(
			parseTessSseEvent(
				'turn.done',
				JSON.stringify({
					turn_id: 'turn-42',
					outcome: 'completed',
					follow_ups: ['a', 'b', 'c', 'd'],
					at: '2026-12-03T10:00:05Z'
				})
			)
		).toEqual({
			type: 'turn.done',
			turnId: 'turn-42',
			outcome: 'completed',
			followUps: ['a', 'b', 'c']
		});
		// `follow_ups` is skipped when empty (tess.rs:558).
		expect(
			parseTessSseEvent('turn.done', '{"turn_id":"t","outcome":"cancelled","at":"x"}')
		).toEqual({ type: 'turn.done', turnId: 't', outcome: 'cancelled', followUps: [] });
		expect(parseTessSseEvent('turn.done', '{"turn_id":"t","at":"x"}')).toBeUndefined();
		expect(parseTessSseEvent('turn.completed', '{"turn_id":"t"}')).toBeUndefined();
	});

	it('suggestion.created decodes the proposal (summary, rationale, input, numeric revision)', () => {
		const ev = parseTessSseEvent(
			'suggestion.created',
			JSON.stringify({
				suggestion: SUGGESTION_VIEW,
				ui_block: { suggestion_id: 'sug-1' },
				at: '2026-12-03T10:00:02Z'
			})
		);
		expect(ev).toEqual({
			type: 'ui.block',
			blocks: [
				{
					kind: 'action_proposal',
					proposal: {
						id: 'sug-1',
						kind: 'project create',
						title: 'Create project iOS App',
						summary: 'You asked for an iOS project.',
						consequence: undefined,
						risk: 'reversible',
						ctaLabel: 'Apply change',
						parameters: [
							{ label: 'name', value: 'iOS App' },
							{ label: 'office', value: 'hq' },
							{ label: 'budget_cents', value: '5000' }
						],
						expectedRevision: 4,
						status: 'pending'
					}
				}
			]
		});
		const stale = { ...SUGGESTION_VIEW, status: 'applied' };
		expect(
			parseTessSseEvent('suggestion.created', JSON.stringify({ suggestion: stale, ui_block: {} }))
		).toBeUndefined();
		const noInput = { ...SUGGESTION_VIEW, input: undefined };
		expect(
			parseTessSseEvent('suggestion.created', JSON.stringify({ suggestion: noInput, ui_block: {} }))
		).toBeUndefined();
	});

	it('ui.block decodes { ui_block } with links, metrics, safe navigation, and at most 3 follow-ups', () => {
		const ev = parseTessSseEvent(
			'ui.block',
			JSON.stringify({ ui_block: UI_BLOCK, at: '2026-12-03T10:00:03Z' })
		);
		expect(ev).toEqual({
			type: 'ui.block',
			blocks: [
				{
					kind: 'entity_list',
					title: 'Where things stand',
					items: [
						{
							id: 'p-2',
							ref: 'P-2',
							title: 'iOS App',
							badge: 'project',
							href: '/projects/p-2'
						}
					]
				},
				{
					kind: 'metrics',
					title: 'Where things stand',
					metrics: [{ label: 'Open tasks', value: '12', note: 'tasks', tone: 'warn' }]
				},
				{
					kind: 'navigation',
					title: 'Where things stand',
					items: [{ title: 'Open work', href: '/work' }]
				},
				{
					kind: 'follow_ups',
					prompts: ['Show blocked tasks', 'Check budget', 'Who is idle?']
				}
			]
		});
		expect(parseTessSseEvent('ui.block', '{"kind":"metrics","metrics":[]}')).toBeUndefined();
		expect(parseTessSseEvent('ui.block', '{"ui_block":{}}')).toBeUndefined();
	});

	it('streams frames in order, ends on turn.done, and ignores unknown or malformed events', async () => {
		const session: TessSessionTransport = {
			submit: vi.fn(),
			openSseStream: vi
				.fn()
				.mockResolvedValueOnce(
					new Response(
						sseStream([
							': keepalive\n\n',
							'id: 1\nevent: turn.started\ndata: {"turn_id":"turn-42","at":"t"}\n\n',
							'id: 2\nevent: tool.progress\ndata: {"id":"c1","label":"Checking","state":"running","started_at":100,"at":"t"}\n\n',
							'id: 3\nevent: resync\ndata: {"reason":"lagged","head_seq":3}\n\n',
							'id: 4\nevent: text.delta\ndata: {"delta":"Hello","at":"t"}\n\n',
							'id: 5\nevent: ui.block\ndata: not-json\n\n',
							`id: 6\nevent: suggestion.created\ndata: ${JSON.stringify({ suggestion: SUGGESTION_VIEW, ui_block: {} })}\n\n`,
							'id: 7\nevent: turn.done\ndata: {"turn_id":"turn-42","outcome":"completed","follow_ups":["Next?"],"at":"t"}\n\n'
						]),
						{ status: 200, headers: { 'Content-Type': 'text/event-stream' } }
					)
				)
		};
		const api = createHttpTessApi({ session });
		const received: TessStreamEvent[] = [];
		let done = false;
		await api.streamTurn('org-1', 'turn-42', '/ignored', {
			onEvent: (ev) => received.push(ev),
			onDone: () => {
				done = true;
			}
		});
		expect(done).toBe(true);
		expect(received.map((e) => e.type)).toEqual([
			'turn.started',
			'tool.progress',
			'text.delta',
			'ui.block',
			'turn.done'
		]);
	});

	it('apply sends the numeric expected_revision and maps errors by code, not status or text', async () => {
		const submit = vi
			.fn()
			.mockResolvedValueOnce({
				status: 200,
				body: {
					ok: true,
					result: {
						suggestion: { ...SUGGESTION_VIEW, status: 'applied' },
						applied_result: {},
						attribution: { actor_member_id: 'owner-1', proposed_by_member_id: 'tess-1' },
						receipt: {
							summary: 'Created project iOS App (P-2).',
							entity_href: '/projects/p-2',
							entity_label: 'Open iOS App',
							applied_at: '2026-12-03T10:01:00Z'
						}
					}
				}
			})
			.mockResolvedValueOnce({
				status: 409,
				body: { ok: false, error: { code: 'conflict', message: 'something else entirely' } }
			})
			.mockResolvedValueOnce({
				status: 409,
				body: { ok: false, error: { code: 'already_exists', message: 'conflict' } }
			});
		const api = createHttpTessApi({ session: { submit, openSseStream: vi.fn() } });

		const okRes = await api.applyProposal('org-1', 'sug-1', 4);
		expect(submit).toHaveBeenNthCalledWith(
			1,
			'/api/v1/organizations/org-1/tess/proposals/sug-1/apply',
			{ expected_revision: 4 },
			undefined
		);
		expect(okRes).toEqual({
			ok: true,
			receipt: {
				summary: 'Created project iOS App (P-2).',
				entityHref: '/projects/p-2',
				entityLabel: 'Open iOS App',
				appliedAt: '2026-12-03T10:01:00Z'
			}
		});

		const conflict = await api.applyProposal('org-1', 'sug-2', 7);
		expect(conflict).toMatchObject({ ok: false, code: 'conflict' });
		const other = await api.applyProposal('org-1', 'sug-3');
		expect(submit).toHaveBeenNthCalledWith(3, expect.any(String), {}, undefined);
		expect(other).toMatchObject({ ok: false, code: 'error' });
	});

	it('auto-links canonical refs safely (including office-prefixed T-B37)', () => {
		expect(splitCanonicalRefSegments('Review T-12, T-B37, and BUG-4 now.')).toEqual([
			{ text: 'Review ' },
			{ text: 'T-12', href: '/work/T-12' },
			{ text: ', ' },
			{ text: 'T-B37', href: '/work/T-B37' },
			{ text: ', and ' },
			{ text: 'BUG-4', href: '/work/BUG-4' },
			{ text: ' now.' }
		]);
	});
});

describe('Tess HTTP client', () => {
	it('decodes streaming ask responses and returns unavailable on 404', async () => {
		const session: TessSessionTransport = {
			submit: vi
				.fn()
				.mockResolvedValueOnce({
					status: 200,
					body: { ok: true, result: { turn_id: 'turn-42', status: 'streaming' } }
				})
				.mockResolvedValueOnce({ status: 404, body: undefined }),
			openSseStream: vi.fn()
		};
		const api = createHttpTessApi({ session });
		expect(await api.ask('org-1', { prompt: 'Create an iOS project' })).toEqual({
			kind: 'streaming',
			turnId: 'turn-42',
			streamUrl: '/api/v1/organizations/org-1/tess/turns/turn-42/stream'
		});
		expect((await api.ask('org-1', { prompt: 'Hello' })).kind).toBe('unavailable');
	});

	it('preserves SSE events when CRLF splits across chunks and keeps indented data whitespace', async () => {
		const encoder = new TextEncoder();
		const body = new ReadableStream<Uint8Array>({
			start(controller) {
				controller.enqueue(encoder.encode('event: text.delta\r'));
				controller.enqueue(encoder.encode('\ndata:  {"delta":"  indented"}\r\n\r\n'));
				controller.close();
			}
		});
		const openSseStream = vi
			.fn()
			.mockResolvedValueOnce(
				new Response(body, { status: 200, headers: { 'Content-Type': 'text/event-stream' } })
			);
		const api = createHttpTessApi({
			session: { submit: vi.fn(), openSseStream }
		});
		const events: TessStreamEvent[] = [];
		await api.streamTurn('org-1', 'turn-crlf', '/ignored/evil/path', {
			onEvent: (ev) => events.push(ev)
		});
		expect(openSseStream).toHaveBeenCalledWith(
			'/api/v1/organizations/org-1/tess/turns/turn-crlf/stream',
			undefined
		);
		expect(events).toEqual([{ type: 'text.delta', delta: '  indented' }]);
	});
});
