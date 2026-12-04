import { describe, expect, it, vi } from 'vitest';
import type { GatewayHttpTransport, GatewayReply } from '$lib/platform/http/gateway-errors';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import { inboxApi } from './api';
import { createHttpInboxApi } from './http-api';

const ORG = '0193a5c0-0000-7000-8000-000000000001';
const INBOX_PATH = `/api/v1/organizations/${ORG}/inbox`;
const ANSWER_PATH = `/api/v1/organizations/${ORG}/chat/answer`;
const REPLY_PATH = `/api/v1/organizations/${ORG}/chat/reply`;
const DONE_PATH = `/api/v1/organizations/${ORG}/chat/done`;
const DEFER_PATH = `/api/v1/organizations/${ORG}/chat/defer`;
const UNSNOOZE_PATH = `/api/v1/organizations/${ORG}/chat/unsnooze`;
const CHAT_INBOX_PATH = `/api/v1/organizations/${ORG}/chat/inbox`;

function ok(result: unknown): GatewayReply {
	return { status: 200, body: { result } };
}

describe('createHttpInboxApi (real InboxListResult wire schema)', () => {
	it('asks to keep a cancelled refusal only for the unified Inbox read, which reports it as a denial', async () => {
		const read = vi.fn<GatewayHttpTransport['read']>(async (path) =>
			path === INBOX_PATH ? ok({ items: [], degraded: [] }) : ok({ pending: [] })
		);
		const submit = vi.fn<GatewayHttpTransport['submit']>(async () => ok({ items: [] }));
		const { signal } = new AbortController();
		await createHttpInboxApi({ http: { read, submit } }).list(ORG, signal);
		expect(read.mock.calls).toEqual([
			[INBOX_PATH, signal, { retainRefusalOnCancel: true }],
			[`/api/v1/organizations/${ORG}/external-auth/pending`, signal]
		]);
		expect(submit.mock.calls).toEqual([
			[CHAT_INBOX_PATH, { state: 'snoozed', limit: 100 }, signal]
		]);
	});

	it("reports the read's feed positions and subscribes from the positions it is given", async () => {
		const read = vi.fn<GatewayHttpTransport['read']>(async (path) =>
			path === INBOX_PATH
				? ok({ items: [], org_position: { epoch: 1, seq: 7 } })
				: ok({ pending: [] })
		);
		const submit = vi.fn<GatewayHttpTransport['submit']>(async () => ok({ items: [] }));
		const subscribe = vi.fn(() => () => {});
		const api = createHttpInboxApi({ http: { read, submit }, subscribe });
		const onPositions = vi.fn();
		await api.list(ORG, undefined, undefined, undefined, onPositions);
		expect(onPositions).toHaveBeenCalledExactlyOnceWith({ org: { epoch: 1, seq: 7 } });
		const onChange = vi.fn();
		await api.subscribe(ORG, onPositions.mock.calls[0][0], onChange);
		expect(subscribe).toHaveBeenCalledExactlyOnceWith(ORG, { org: { epoch: 1, seq: 7 } }, onChange);
	});

	it('decodes real wire ref, as_of object, degraded[], tagged actions, and bare string options safely', async () => {
		const http: GatewayHttpTransport = {
			read: vi.fn().mockResolvedValue(
				ok({
					as_of: { epoch: 1, seq: 42 },
					counts: { approvals: 1, questions: 2, decisions: 1, problems: 0, total: 4 },
					degraded: [],
					items: [
						{
							ref: 'off-1:msg:ask-1',
							source: 'approval',
							kind: 'approval',
							member: { id: 'm-kai', name: 'Kai Lindqvist', kind: 'agent' },
							team: { id: 't-plat', name: 'Platform' },
							project: { id: 'p-atlas', name: 'Atlas' },
							summary: 'Publish 0.2 release notes',
							context: 'Needs owner sign-off before tag.',
							recommendation: 'Approve once tests pass',
							created_at_ms: Date.parse('2026-11-21T11:30:00Z'),
							expires_at_ms: Date.parse('2026-11-21T14:00:00Z'),
							state: 'open',
							clears: 'answered',
							dismissable: false,
							actions: [
								{
									type: 'call',
									label: 'Approve',
									op: 'chat.answer',
									params: { option_id: 'approve' },
									fresh: true
								},
								{
									type: 'call',
									label: 'Reject',
									op: 'chat.answer',
									params: { option_id: 'reject' },
									fresh: true
								},
								{
									type: 'open',
									label: 'View approval in Chat',
									open: { target: 'message', id: 'ask-1' }
								}
							]
						},
						{
							ref: 'off-1:msg:ask-2',
							source: 'ask',
							kind: 'decision',
							member: 'm-sam',
							summary: 'Pick rollout target',
							options: ['Staging', 'Production'],
							created_at_ms: Date.parse('2026-11-21T11:45:00Z'),
							state: 'open',
							clears: 'answered',
							dismissable: true,
							actions: [
								{ type: 'call', label: 'Answer', op: 'chat.answer', params: {}, fresh: true },
								{ type: 'open', label: 'Answer in Chat', open: { target: 'message', id: 'ask-2' } }
							]
						},
						{
							ref: 'off-1:msg:mail-1',
							source: 'mailbox',
							kind: 'question',
							member: { id: 'm-noor', name: 'Noor Haddad', kind: 'agent' },
							summary: 'Can you check the design draft?',
							created_at_ms: Date.parse('2026-11-21T11:50:00Z'),
							state: 'open',
							clears: 'replied',
							dismissable: true,
							actions: [
								{ type: 'call', label: 'Reply', op: 'chat.reply', params: {}, fresh: true },
								{ type: 'call', label: 'Done', op: 'chat.done', params: {}, fresh: true }
							]
						},
						{
							ref: 'off-1:msg:ask-3',
							source: 'ask',
							kind: 'question',
							member: { id: 'm-sam', name: 'Sam Okafor', kind: 'agent' },
							summary: 'Already answered question',
							created_at_ms: Date.parse('2026-11-21T10:00:00Z'),
							handled_at_ms: Date.parse('2026-11-21T10:15:00Z'),
							outcome: 'Answered',
							state: 'handled',
							clears: 'answered',
							dismissable: false,
							actions: []
						}
					]
				})
			),
			submit: vi.fn()
		};

		const api = createHttpInboxApi({ http, now: () => '2026-11-21T12:00:00Z' });
		const items = await api.list(ORG);

		expect(http.read).toHaveBeenCalledWith(INBOX_PATH, undefined, { retainRefusalOnCancel: true });
		expect(items).toHaveLength(4);
		expect(items.every((item) => item.fromOpenInbox)).toBe(true);
		expect(items[0]).toMatchObject({
			id: 'off-1:msg:ask-1',
			kind: 'approval',
			source: 'Chat approval',
			actions: ['approve', 'deny'],
			open: { path: '/chat?m=ask-1', label: 'View approval in Chat' },
			state: 'open'
		});
		// Bare string `options` must NOT emit `choose` or send labels as option IDs; user opens in Chat or dismisses.
		expect(items[1]).toMatchObject({
			id: 'off-1:msg:ask-2',
			kind: 'decision',
			actions: ['dismiss'],
			open: { path: '/chat?m=ask-2', label: 'Answer in Chat' }
		});
		expect(items[1].choices).toBeUndefined();
		expect(items[2]).toMatchObject({
			id: 'off-1:msg:mail-1',
			source: 'Chat message',
			actions: ['reply', 'dismiss'],
			open: { path: '/chat?m=mail-1', label: 'Open in Chat' }
		});
		expect(items[3]).toMatchObject({
			id: 'off-1:msg:ask-3',
			state: 'handled',
			actions: [],
			handled: { outcome: 'Answered', at: '2026-11-21T10:15:00.000Z' }
		});
	});

	it('routes mailbox replies to /chat/reply, ask/approval actions to /chat/answer, and dismiss to /chat/done', async () => {
		const submit = vi.fn().mockResolvedValue(ok({ ok: true }));
		const http: GatewayHttpTransport = {
			read: vi.fn().mockResolvedValue(
				ok({
					as_of: { epoch: 1, seq: 9 },
					degraded: [],
					items: [
						{
							ref: 'off-1:msg:m-ask',
							source: 'approval',
							kind: 'approval',
							summary: 'Approve deploy',
							state: 'open',
							clears: 'answered',
							dismissable: true,
							actions: [
								{ type: 'call', op: 'chat.answer', params: { option_id: 'approve' } },
								{ type: 'call', op: 'chat.answer', params: { option_id: 'deny' } }
							]
						},
						{
							ref: 'off-1:msg:m-mail',
							source: 'mailbox',
							kind: 'question',
							summary: 'Quick ping',
							state: 'open',
							clears: 'replied',
							dismissable: true,
							actions: []
						}
					]
				})
			),
			submit
		};
		const api = createHttpInboxApi({
			http,
			now: () => '2026-11-21T12:05:00Z',
			newId: () => '0193a5c0-0000-7000-8000-000000000099'
		});
		const onChange = vi.fn();
		const stop = await api.subscribe(ORG, undefined, onChange);

		await api.list(ORG);

		await api.act(ORG, 'off-1:msg:m-ask', { type: 'approve' });
		expect(submit).toHaveBeenLastCalledWith(ANSWER_PATH, { ask_id: 'm-ask', option_id: 'approve' });

		await api.list(ORG);
		await api.act(ORG, 'off-1:msg:m-ask', { type: 'deny', reason: 'Wait for QA' });
		expect(submit).toHaveBeenLastCalledWith(ANSWER_PATH, {
			ask_id: 'm-ask',
			option_id: 'deny',
			text: 'Wait for QA'
		});

		await api.act(ORG, 'off-1:msg:m-mail', { type: 'reply', text: 'Looks good' });
		expect(submit).toHaveBeenLastCalledWith(REPLY_PATH, {
			id: '0193a5c0-0000-7000-8000-000000000099',
			to_id: 'm-mail',
			body: 'Looks good'
		});

		await api.act(ORG, 'off-1:msg:m-mail', { type: 'dismiss' });
		expect(submit).toHaveBeenLastCalledWith(DONE_PATH, { id: 'm-mail' });
		expect(onChange).toHaveBeenCalledTimes(4);
		stop();
	});

	it('preserves structured approval questions and submits exactly the selected answers', async () => {
		const questions = [
			{
				id: 'scope',
				question_type: 'choice',
				prompt: 'Which scope?',
				options: [
					{ id: 'scoped', label: 'Scoped access' },
					{ id: 'none', label: 'No access' }
				]
			},
			{ id: 'why', question_type: 'free_text', prompt: 'Why?' }
		];
		const approval = {
			ref: 'off-1:msg:structured',
			kind: 'approval',
			source: 'approval',
			state: 'open',
			summary: 'Choose access',
			options: questions[0].options,
			questions,
			actions: [{ type: 'call', op: 'chat.answer', params: { option_id: 'approve' } }]
		};
		const read = vi.fn<GatewayHttpTransport['read']>(async (path) =>
			path === INBOX_PATH
				? ok({
						items: [
							approval,
							{
								...approval,
								ref: 'off-1:msg:single',
								questions: [{ ...questions[0], allow_multiple: true }]
							}
						]
					})
				: ok({ pending: [] })
		);
		const submit = vi.fn<GatewayHttpTransport['submit']>(async () => ok({ items: [] }));
		const api = createHttpInboxApi({ http: { read, submit } });
		const [multi, single] = await api.list(ORG);
		expect(multi.questions).toEqual(questions);
		expect(multi.actions).toEqual(['answer']);
		expect(single.actions).toEqual(['answer']);
		const answers = [
			{ question_id: 'scope', option_ids: ['scoped'] },
			{ question_id: 'why', text: 'Least privilege' }
		];
		await api.act(ORG, multi.id, { type: 'answer', answers });
		expect(submit).toHaveBeenLastCalledWith(ANSWER_PATH, { ask_id: 'structured', answers });
		await api.act(ORG, single.id, { type: 'answer', answers: answers.slice(0, 1) });
		expect(submit).toHaveBeenLastCalledWith(ANSWER_PATH, {
			ask_id: 'single',
			answers: answers.slice(0, 1)
		});
	});

	it('keeps typed single questions inline and submits exact approval IDs after snooze', async () => {
		const call = (id?: string) => ({
			type: 'call',
			op: 'chat.answer',
			params: id ? { option_id: id } : {}
		});
		const item = (id: string, kind: string, question: object, actions: object[]) => ({
			ref: 'off-1:msg:' + id,
			source: kind === 'approval' ? 'approval' : 'ask',
			kind,
			state: 'open',
			summary: id,
			dismissable: true,
			questions: [question],
			actions
		});
		const yesNo = { id: 'q', prompt: 'Proceed?', question_type: 'yes_no', default_option: 'yes' };
		const approvalChoice = {
			id: 'q',
			prompt: 'Proceed?',
			question_type: 'choice',
			options: [
				{ id: 'accept', label: 'Accept' },
				{ id: 'decline', label: 'Decline' }
			]
		};
		const read = vi.fn<GatewayHttpTransport['read']>(async (path) =>
			path === INBOX_PATH
				? ok({
						items: [
							item(
								'choice',
								'decision',
								{
									id: 'q',
									prompt: 'Pick',
									question_type: 'choice',
									default_option: 'timed',
									options: [
										{ id: 'timed', label: 'Timed', description: 'One hour' },
										{ id: 'fixed', label: 'Fixed', is_default: false }
									]
								},
								[call()]
							),
							item('yes-no', 'question', yesNo, [call('yes'), call('no')]),
							item('approval-yes', 'approval', yesNo, [call('yes'), call('no')]),
							item('approval-choice', 'approval', approvalChoice, [
								call('accept'),
								call('decline')
							]),
							item('text', 'question', { id: 'q', prompt: 'Why?', question_type: 'free_text' }, [
								call()
							]),
							item('invalid', 'question', { id: 'q', prompt: 'Pick', question_type: 'choice' }, [
								call()
							])
						]
					})
				: ok({ pending: [] })
		);
		const submit = vi.fn<GatewayHttpTransport['submit']>(async () => ok({}));
		const api = createHttpInboxApi({ http: { read, submit } });
		const [choice, yes, approvalYes, approvalChoiceItem, text, invalid] = await api.list(ORG);
		expect(choice.actions).toEqual(['choose', 'dismiss']);
		expect(choice.choices).toEqual([
			{ id: 'timed', label: 'Timed', description: 'One hour', is_default: true },
			{ id: 'fixed', label: 'Fixed', is_default: false }
		]);
		expect(yes.actions).toEqual(['choose', 'dismiss']);
		expect(yes.choices).toEqual([
			{ id: 'yes', label: 'Yes', is_default: true },
			{ id: 'no', label: 'No' }
		]);
		expect(approvalYes.actions).toEqual(['approve', 'deny', 'dismiss']);
		expect(approvalChoiceItem.actions).toEqual(['approve', 'deny', 'dismiss']);
		expect(text.actions).toEqual(['reply', 'dismiss']);
		expect(invalid.actions).toEqual(['dismiss']);
		await api.act(ORG, yes.id, { type: 'choose', choice: 'no' });
		expect(submit).toHaveBeenLastCalledWith(ANSWER_PATH, { ask_id: 'yes-no', option_id: 'no' });
		await api.defer(ORG, approvalYes.id, '2026-12-04T14:00:00Z');
		await api.unsnooze(ORG, approvalYes.id);
		await api.act(ORG, approvalYes.id, { type: 'approve' });
		expect(submit).toHaveBeenLastCalledWith(ANSWER_PATH, {
			ask_id: 'approval-yes',
			option_id: 'yes'
		});
		await api.act(ORG, approvalChoiceItem.id, { type: 'deny', reason: 'Not yet' });
		expect(submit).toHaveBeenLastCalledWith(ANSWER_PATH, {
			ask_id: 'approval-choice',
			option_id: 'decline',
			text: 'Not yet'
		});
	});

	it('retains and executes Dismiss for a required ask after its reply cutoff', async () => {
		const read = vi.fn<GatewayHttpTransport['read']>(async (path) =>
			path === INBOX_PATH
				? ok({
						items: [
							{
								ref: 'off-1:msg:expired',
								source: 'ask',
								kind: 'question',
								summary: 'Expired ask',
								required: true,
								dismissable: true,
								expires_at_ms: 1,
								state: 'open',
								questions: [{ id: 'q', question_type: 'free_text', prompt: 'Reply?' }]
							}
						]
					})
				: ok({ pending: [] })
		);
		const submit = vi.fn<GatewayHttpTransport['submit']>(async () => ok({ items: [] }));
		const api = createHttpInboxApi({ http: { read, submit } });
		const [item] = await api.list(ORG);
		expect(item.actions).toContain('dismiss');
		const handled = await api.act(ORG, item.id, { type: 'dismiss' });
		expect(submit).toHaveBeenLastCalledWith(DONE_PATH, { id: 'expired' });
		expect(handled.state).toBe('handled');
	});

	it('labels every wire source in words', async () => {
		const sources = ['org', 'reviews', 'tool_approval', 'mailbox', 'mystery'];
		const read = vi.fn<GatewayHttpTransport['read']>(async (path) =>
			path === INBOX_PATH
				? ok({
						items: sources.map((source) => ({
							ref: `off-1:${source}:1`,
							source,
							kind: 'decision',
							summary: source
						}))
					})
				: ok({ pending: [] })
		);
		const api = createHttpInboxApi({ http: { read, submit: vi.fn() } });
		expect((await api.list(ORG)).map((i) => i.source)).toEqual([
			'Organization',
			'Review',
			'Tool approval',
			'Chat message',
			'Decision'
		]);
	});

	it('decodes optional tool approval context without inventing missing values', async () => {
		const work_ref = { key: 'T-A12', title: 'Run checks' };
		const command_preview = 'cargo test --locked';
		const entries = [
			{ work_ref, command_preview },
			{},
			{ work_ref: { key: 'T-A12' }, command_preview: '   ' },
			{ work_ref: { key: 12, title: 'Run checks' }, command_preview: 42 },
			{ work_ref: { key: 'T-A12', title: ' ' }, command_preview: '' },
			{ source: 'org', work_ref, command_preview }
		];
		const read = vi.fn<GatewayHttpTransport['read']>(async (path) =>
			path === INBOX_PATH
				? ok({
						items: entries.map((entry, index) => ({
							ref: `off-1:tool_approval:emp-1:${index}`,
							source: 'tool_approval',
							kind: 'approval',
							summary: 'Approval required',
							...entry
						}))
					})
				: ok({ pending: [] })
		);
		const items = await createHttpInboxApi({ http: { read, submit: vi.fn() } }).list(ORG);
		expect(items[0]).toMatchObject({ work_ref, command_preview });
		for (const item of items.slice(1)) {
			expect(item).not.toHaveProperty('work_ref');
			expect(item).not.toHaveProperty('command_preview');
		}
	});

	it('sends tool approvals to the agent approvals route, reusing command_id only after an unknown outcome', async () => {
		const ref = 'off-1:tool_approval:emp-1:ap-7';
		const call = (label: string, decision: string, extra = {}) => ({
			type: 'call',
			label,
			op: 'member.session_approval',
			params: { employee_id: 'emp-1', approval_id: 'ap-7', decision },
			fresh: ['command_id'],
			...extra
		});
		const read = vi.fn<GatewayHttpTransport['read']>(async (path) =>
			path === INBOX_PATH
				? ok({
						items: [
							{
								ref,
								source: 'tool_approval',
								kind: 'approval',
								member: 'emp-1',
								summary: 'Ada requests approval to use Bash',
								actions: [
									call('Allow once', 'allow_once'),
									call('Allow always', 'allow_always'),
									call('Deny', 'deny', { input: { field: 'reason', max_chars: 500 } }),
									{ type: 'call', op: 'member.session_approval', params: {}, fresh: [] },
									call('Proto', '__proto__'),
									call('Ctor', 'constructor'),
									{ type: 'open', label: 'Open agent', open: { target: 'member', id: 'emp-1' } }
								]
							},
							{ ref: 'off-1:run:r9', kind: 'approval', summary: 'Unsupported', actions: [] }
						]
					})
				: ok({ pending: [] })
		);
		let lose = true;
		const submit = vi.fn<GatewayHttpTransport['submit']>(async (path) => {
			if (path.endsWith('/approvals') && lose) {
				lose = false;
				throw new Error('connection reset');
			}
			return ok({ items: [] });
		});
		const api = createHttpInboxApi({ http: { read, submit } });
		const [item, unsupported] = await api.list(ORG);
		expect(item.actions).toEqual(['approve', 'deny']);
		expect(item.approve_label).toBe('Allow once');
		expect(item.source).toBe('Tool approval');
		expect(unsupported.actions).toEqual([]);
		expect(unsupported.source).toBe('Approval');

		const path = `/api/v1/organizations/${ORG}/agents/emp-1/approvals`;
		await expect(
			api.act(ORG, ref, { type: 'deny', reason: ' Not on prod ' })
		).rejects.toMatchObject({
			code: 'unavailable'
		});
		const handled = await api.act(ORG, ref, { type: 'deny', reason: ' Not on prod ' });
		const approvals = submit.mock.calls.filter(([p]) => p === path).map(([, body]) => body);
		const commandId = (approvals[0] as { command_id: string }).command_id;
		expect(commandId).toMatch(
			/^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
		);
		const deny = {
			command_id: commandId,
			approval_id: 'ap-7',
			decision: 'deny',
			reason: 'Not on prod'
		};
		expect(approvals).toEqual([deny, deny]);
		expect(handled).toMatchObject({
			state: 'handled',
			handled: { outcome: 'Denied: Not on prod' }
		});

		await api.list(ORG);
		await api.act(ORG, ref, { type: 'approve' });
		const approve = submit.mock.lastCall!;
		expect(approve[0]).toBe(path);
		expect(approve[1]).toEqual({
			command_id: expect.stringMatching(/^[0-9a-f-]{36}$/),
			approval_id: 'ap-7',
			decision: 'allow_once'
		});
		expect((approve[1] as { command_id: string }).command_id).not.toBe(commandId);
	});

	it('forgets an unsettled tool-approval command_id when the session ends', async () => {
		let ended: (() => void) | undefined;
		vi.spyOn(appSession, 'onSessionEnded').mockImplementationOnce((listener) => {
			ended = () => listener(undefined);
			return () => {};
		});
		const ref = 'off-1:tool_approval:emp-1:ap-7';
		const read = vi.fn<GatewayHttpTransport['read']>(async (path) =>
			path === INBOX_PATH
				? ok({
						items: [
							{
								ref,
								source: 'tool_approval',
								kind: 'approval',
								member: 'emp-1',
								summary: 'Ada requests approval to use Bash',
								actions: [
									{
										type: 'call',
										label: 'Allow once',
										op: 'member.session_approval',
										params: { employee_id: 'emp-1', approval_id: 'ap-7', decision: 'allow_once' },
										fresh: ['command_id']
									}
								]
							}
						]
					})
				: ok({ pending: [] })
		);
		const submit = vi.fn<GatewayHttpTransport['submit']>(async () => {
			throw new Error('connection reset');
		});
		const api = createHttpInboxApi({ http: { read, submit } });
		await api.list(ORG);
		await expect(api.act(ORG, ref, { type: 'approve' })).rejects.toBeTruthy();
		ended!();
		await expect(api.act(ORG, ref, { type: 'approve' })).rejects.toBeTruthy();
		const [first, second] = submit.mock.calls.map(
			([, b]) => (b as { command_id: string }).command_id
		);
		expect(second).not.toBe(first);
	});

	it('fails closed on non-message references, gateway errors, and signed-out inboxApi', async () => {
		const http: GatewayHttpTransport = {
			read: vi.fn().mockResolvedValue({
				status: 503,
				body: { ok: false, error: { code: 'unavailable', message: 'Office offline' } }
			}),
			submit: vi.fn()
		};
		const api = createHttpInboxApi({ http });
		await expect(api.list(ORG)).rejects.toMatchObject({
			source: 'api',
			code: 'unavailable',
			message: 'Office offline'
		});
		await expect(api.act(ORG, 'off-1:run:r9', { type: 'approve' })).rejects.toMatchObject({
			source: 'api',
			code: 'unsupported'
		});

		await expect(inboxApi.list(ORG)).rejects.toMatchObject({ source: 'api', code: 'unavailable' });
		await expect(inboxApi.act(ORG, 'off-1:msg:m1', { type: 'approve' })).rejects.toMatchObject({
			source: 'api',
			code: 'unavailable'
		});
		await expect(inboxApi.defer(ORG, 'off-1:msg:m1', '2026-11-24T09:00:00Z')).rejects.toMatchObject(
			{
				source: 'api',
				code: 'unavailable'
			}
		);
		await expect(inboxApi.unsnooze(ORG, 'off-1:msg:m1')).rejects.toMatchObject({
			source: 'api',
			code: 'unavailable'
		});
		await expect(inboxApi.subscribe(ORG, undefined, () => undefined)).rejects.toMatchObject({
			source: 'api',
			code: 'unavailable'
		});
	});

	it.each([
		{ scenario: 'one ordered snapshot', complete: true, snapshot: 'a'.repeat(64), offset: 100 },
		{ scenario: 'changed order', complete: false, snapshot: 'b'.repeat(64), offset: 100 },
		{ scenario: 'legacy response', complete: false, snapshot: undefined, offset: 100 },
		{ scenario: 'noncontiguous offset', complete: false, snapshot: 'a'.repeat(64), offset: 101 },
		{ scenario: 'duplicate across pages', complete: false, snapshot: 'a'.repeat(64), offset: 100 }
	])(
		'only confirms Snoozed absence across $scenario',
		async ({ scenario, complete, snapshot, offset }) => {
			const firstPageItems = Array.from({ length: 100 }, (_, i) => ({
				id: `snoozed-${i}`,
				state: 'snoozed'
			}));
			const lastId = scenario === 'duplicate across pages' ? 'snoozed-0' : 'last-snoozed';
			const submit = vi.fn(async (_path, body: { cursor?: number }) =>
				body.cursor === undefined
					? ok({ items: firstPageItems, next_cursor: offset, snoozed_snapshot: 'a'.repeat(64) })
					: ok({ items: [{ id: lastId, state: 'snoozed' }], snoozed_snapshot: snapshot })
			);
			const api = createHttpInboxApi({
				http: { read: async () => ok({ items: [] }), submit }
			});
			const receiveCoverage = vi.fn();

			await api.list(ORG, undefined, undefined, receiveCoverage);
			expect(receiveCoverage).toHaveBeenCalledOnce();
			expect(receiveCoverage).toHaveBeenCalledWith({
				complete,
				messageIds: [...new Set([...firstPageItems.map(({ id }) => id), lastId])]
			});
		}
	);

	it.each([undefined, 'malformed', 'a'.repeat(64)])(
		'requires an Office proof on a terminal first Snoozed page (%s)',
		async (snapshot) => {
			let items: { id: string; state: string }[] = [];
			const http: GatewayHttpTransport = {
				read: async () => ok({ items: [] }),
				submit: async (path) =>
					path === CHAT_INBOX_PATH ? ok({ items, snoozed_snapshot: snapshot }) : ok({ items: [] })
			};
			const api = createHttpInboxApi({ http });
			const receiveCoverage = vi.fn();
			const complete = snapshot === 'a'.repeat(64);

			await api.list(ORG, undefined, undefined, receiveCoverage);
			expect(receiveCoverage).toHaveBeenLastCalledWith(
				complete ? { messageIds: [], complete } : undefined
			);
			items = [{ id: 'still-snoozed', state: 'snoozed' }];
			await api.list(ORG, undefined, undefined, receiveCoverage);
			expect(receiveCoverage).toHaveBeenLastCalledWith({
				messageIds: ['still-snoozed'],
				complete
			});
		}
	);

	it('merges paginated snoozed chat items on real { result } envelope, marks non-msg unsnoozeable, surfaces snoozed errors, and routes defer/unsnooze (TASK-81)', async () => {
		const submit = vi.fn().mockImplementation(async (path: string, body?: { cursor?: number }) => {
			if (path === CHAT_INBOX_PATH) {
				if (body?.cursor === 11) {
					return ok({
						items: [
							{
								id: 'snz-2',
								conversation_id: 'conv-2',
								thread_id: 'snz-2',
								from_member_id: 'm-kai',
								from_display_name: 'Kai',
								kind: 'msg',
								priority: 'normal',
								urgent: false,
								subject: 'Second page snoozed item',
								created_at: '2026-11-21T08:05:00.000Z',
								state: 'snoozed',
								triage_gen: 1,
								snoozed_until: '2026-11-26T09:00:00.000Z',
								delivered_because: 'direct',
								local_seq: 12,
								attachments: [
									{
										id: 'snoozed-file',
										filename: 'gateway-notes.txt',
										mime_type: 'text/plain',
										byte_count: 32
									}
								]
							}
						]
					});
				}
				return ok({
					items: [
						{
							id: 'snz-1',
							conversation_id: 'conv-1',
							thread_id: 'older/root & evidence',
							from_member_id: 'm-ada',
							from_display_name: 'Ada',
							kind: 'msg',
							priority: 'normal',
							urgent: false,
							subject: 'Follow up on gateway TLS rotation',
							created_at: '2026-11-21T08:00:00.000Z',
							state: 'snoozed',
							triage_gen: 2,
							snoozed_until: '2026-11-24T09:00:00.000Z',
							snooze_note: 'After Monday standup',
							delivered_because: 'direct',
							local_seq: 11
						}
					],
					next_cursor: 11
				});
			}
			if (path === DEFER_PATH) {
				return ok({
					id: 'm-open',
					triage_gen: 1,
					snoozed_until: '2026-11-25T14:00:00.000Z',
					snooze_note: 'Check after release'
				});
			}
			if (path === UNSNOOZE_PATH) {
				return ok({
					id: 'snz-1',
					state: 'unread',
					triage_gen: 3
				});
			}
			return ok({ ok: true });
		});
		const http: GatewayHttpTransport = {
			read: vi.fn().mockResolvedValue(
				ok({
					as_of: { epoch: 1, seq: 12 },
					degraded: [],
					items: [
						{
							ref: 'off-1:msg:m-open',
							source: 'mailbox',
							kind: 'question',
							member: { id: 'm-noor', name: 'Noor Haddad', kind: 'agent' },
							summary: 'Confirm migration checklist',
							created_at_ms: Date.parse('2026-11-21T10:00:00Z'),
							state: 'open',
							clears: 'replied',
							dismissable: true,
							actions: []
						},
						{
							ref: 'off-1:budget:b-1',
							source: 'budget',
							kind: 'problem',
							member: { id: 'm-kai', name: 'Kai', kind: 'agent' },
							summary: 'Daily budget reached',
							created_at_ms: Date.parse('2026-11-21T10:05:00Z'),
							state: 'open',
							clears: 'resolved',
							dismissable: false,
							actions: []
						}
					]
				})
			),
			submit
		};

		const api = createHttpInboxApi({ http, now: () => '2026-11-21T12:00:00Z' });
		const items = await api.list(ORG);
		expect(submit).toHaveBeenCalledWith(CHAT_INBOX_PATH, { state: 'snoozed', limit: 100 });
		expect(submit).toHaveBeenCalledWith(CHAT_INBOX_PATH, {
			state: 'snoozed',
			limit: 100,
			cursor: 11
		});
		expect(items).toHaveLength(4);
		expect(items[0].snoozeable).toBe(true);
		expect(items[1].snoozeable).toBe(false);
		expect(items[2].fromOpenInbox).toBeUndefined();
		expect(items[3].fromOpenInbox).toBeUndefined();
		expect(items[2]).toMatchObject({
			id: 'chat:msg:snz-1',
			title: 'Follow up on gateway TLS rotation',
			state: 'snoozed',
			snoozeable: true,
			snoozed_until: '2026-11-24T09:00:00.000Z',
			snooze_note: 'After Monday standup',
			open: {
				path: '/chat?c=conv-1&m=snz-1&thread=older%2Froot%20%26%20evidence',
				label: 'Open in Chat'
			}
		});
		expect(items[3]).toMatchObject({
			id: 'chat:msg:snz-2',
			state: 'snoozed',
			attachments: [{ id: 'snoozed-file', filename: 'gateway-notes.txt' }]
		});
		expect(api.snoozedError?.(ORG)).toBeUndefined();

		// Transient snoozed-list error keeps active items usable and reports retryable snoozedError.
		submit.mockResolvedValueOnce({
			status: 503,
			body: { error: { code: 'unavailable', message: 'Office temporarily busy' } }
		});
		const activeOnly = await api.list(ORG);
		expect(activeOnly).toHaveLength(2);
		expect(api.snoozedError?.(ORG)).toBe('Office temporarily busy');

		const deferred = await api.defer(
			ORG,
			'off-1:msg:m-open',
			'2026-11-25T14:00:00.000Z',
			'Check after release'
		);
		expect(submit).toHaveBeenCalledWith(DEFER_PATH, {
			id: 'm-open',
			until: { type: 'until', at: '2026-11-25T14:00:00.000Z' },
			note: 'Check after release'
		});
		expect(deferred).toMatchObject({
			id: 'off-1:msg:m-open',
			state: 'snoozed',
			snoozed_until: '2026-11-25T14:00:00.000Z',
			snooze_note: 'Check after release'
		});

		// Refresh after deferring upgrades the cached open target using the raw Chat IDs.
		vi.mocked(http.read).mockResolvedValueOnce(
			ok({ as_of: { epoch: 1, seq: 13 }, degraded: [], items: [] })
		);
		submit.mockResolvedValueOnce(
			ok({
				items: [
					{
						id: 'm-open',
						conversation_id: 'conv-open',
						thread_id: 'm-open',
						from_member_id: 'm-noor',
						from_display_name: 'Noor Haddad',
						kind: 'msg',
						priority: 'normal',
						urgent: false,
						subject: 'Confirm migration checklist',
						created_at: '2026-11-21T10:00:00.000Z',
						state: 'snoozed',
						triage_gen: 2,
						snoozed_until: '2026-11-25T14:00:00.000Z',
						snooze_note: 'Check after release',
						delivered_because: 'direct',
						local_seq: 13
					}
				]
			})
		);
		const afterSnoozeRefresh = await api.list(ORG);
		expect(afterSnoozeRefresh).toHaveLength(1);
		expect(afterSnoozeRefresh[0]).toMatchObject({
			id: 'off-1:msg:m-open',
			state: 'snoozed',
			open: { path: '/chat?c=conv-open&m=m-open&thread=m-open', label: 'Open in Chat' }
		});

		const restored = await api.unsnooze(ORG, 'chat:msg:snz-1');
		expect(submit).toHaveBeenCalledWith(UNSNOOZE_PATH, { id: 'snz-1' });
		expect(restored.state).toBe('open');
		expect(restored.snoozed_until).toBeUndefined();
		expect(restored.snooze_note).toBeUndefined();

		await expect(api.defer(ORG, 'off-1:run:r9', '2026-11-25T14:00:00.000Z')).rejects.toMatchObject({
			source: 'api',
			code: 'unsupported'
		});
		await expect(api.unsnooze(ORG, 'off-1:run:r9')).rejects.toMatchObject({
			source: 'api',
			code: 'unsupported'
		});
	});

	it('prevents stale overlapping refreshes from overwriting newer snoozed state and flags max-page truncation', async () => {
		let releaseSlowSnooze!: (reply: GatewayReply) => void;
		const slowSnooze = new Promise<GatewayReply>((resolve) => {
			releaseSlowSnooze = resolve;
		});
		let callCount = 0;
		const submit = vi.fn().mockImplementation(async () => {
			callCount += 1;
			if (callCount === 1) return slowSnooze;
			return ok({ items: [] });
		});
		const read = vi.fn().mockResolvedValue(ok({ as_of: { epoch: 1, seq: 1 }, items: [] }));
		const api = createHttpInboxApi({ http: { read, submit } });

		const older = api.list(ORG);
		const newer = api.list(ORG);
		await newer;
		expect(api.snoozedError?.(ORG)).toBeUndefined();

		// Older request now fails with 503 — must NOT clobber newer clean state.
		releaseSlowSnooze({
			status: 503,
			body: { error: { code: 'unavailable', message: 'Stale older failure' } }
		});
		await older;
		expect(api.snoozedError?.(ORG)).toBeUndefined();

		// 20 full pages with remaining next_cursor surfaces explicit truncation notice.
		let page = 0;
		const truncApi = createHttpInboxApi({
			http: {
				read: vi.fn().mockResolvedValue(ok({ as_of: { epoch: 1, seq: 2 }, items: [] })),
				submit: vi.fn().mockImplementation(async () => {
					page += 1;
					return ok({ items: [], next_cursor: page * 100 });
				})
			}
		});
		await truncApi.list(ORG);
		expect(truncApi.snoozedError?.(ORG)).toContain('first 2,000 snoozed items');
	});

	it('marks created_at_inferred when gateway omits created_at_ms and preserves recorded timestamps', async () => {
		const api = createHttpInboxApi({
			now: () => '2026-11-24T12:00:00Z',
			http: {
				read: vi.fn().mockResolvedValue(
					ok({
						as_of: { epoch: 1, seq: 99 },
						items: [
							{
								ref: 'off-1:msg:recorded',
								kind: 'approval',
								summary: 'Recorded approval',
								created_at_ms: Date.parse('2026-11-24T02:00:00Z'),
								state: 'open'
							},
							{
								ref: 'off-1:msg:inferred',
								kind: 'approval',
								summary: 'Inferred approval',
								state: 'open'
							}
						]
					})
				),
				submit: vi.fn().mockResolvedValue({ status: 404 })
			}
		});

		const items = await api.list(ORG);
		expect(items).toHaveLength(2);
		expect(items[0].created_at).toBe('2026-11-24T02:00:00.000Z');
		expect(items[0].created_at_inferred).toBeUndefined();
		expect(items[1].created_at).toBe('2026-11-24T12:00:00Z');
		expect(items[1].created_at_inferred).toBe(true);
	});

	it('maps wire member_name onto who.name when member is a raw UUID (TASK-438)', async () => {
		const FORMER_UUID = '99153d0c-4e12-7c9b-915c-ab6f55197b4d';
		const api = createHttpInboxApi({
			http: {
				read: vi.fn().mockResolvedValue(
					ok({
						items: [
							{
								ref: 'off-1:msg:m-former',
								source: 'ask',
								kind: 'question',
								member: FORMER_UUID,
								member_name: 'Tess Admin',
								summary: 'Historical question from offboarded agent',
								state: 'open'
							}
						]
					})
				),
				submit: vi.fn().mockResolvedValue({ status: 404 })
			}
		});

		const items = await api.list(ORG);
		expect(items).toHaveLength(1);
		expect(items[0].who).toEqual({ id: FORMER_UUID, name: 'Tess Admin', kind: 'agent' });
	});

	it('keeps snoozed chat who.name resolvable against snapshot and lets valid from_display_name replace cached raw UUID (TASK-438)', async () => {
		const FORMER_UUID = '99153d0c-4e12-7c9b-915c-ab6f55197b4d';
		const ACTIVE_UUID = '99253d0c-4e12-7c9b-915c-ab6f55197b4e';
		let snoozed = false;
		const api = createHttpInboxApi({
			http: {
				read: vi.fn().mockImplementation(async () =>
					ok({
						items: snoozed
							? []
							: [
									{
										ref: 'off-1:msg:m-cached',
										source: 'mailbox',
										kind: 'question',
										member: FORMER_UUID,
										summary: 'Cached item without member_name',
										state: 'open'
									}
								]
					})
				),
				submit: vi.fn().mockImplementation(async () =>
					ok({
						items: snoozed
							? [
									{
										id: 'm-cached',
										conversation_id: 'c-1',
										from_member_id: FORMER_UUID,
										from_display_name: 'Tess Admin',
										kind: 'msg',
										state: 'snoozed',
										snoozed_until: '2026-12-05T10:00:00Z'
									},
									{
										id: 'm-no-name',
										conversation_id: 'c-1',
										from_member_id: ACTIVE_UUID,
										from_display_name: ACTIVE_UUID,
										kind: 'msg',
										state: 'snoozed',
										snoozed_until: '2026-12-05T10:00:00Z'
									}
								]
							: []
					})
				)
			}
		});

		await api.list(ORG);
		snoozed = true;
		const items = await api.list(ORG);
		const cached = items.find((i) => i.snoozedChatMessageId === 'm-cached')!;
		const noName = items.find((i) => i.snoozedChatMessageId === 'm-no-name')!;
		expect(cached.who.name).toBe('Tess Admin');
		expect(noName.who.name).toBe(ACTIVE_UUID);
		expect(noName.title).toBe('Snoozed message from Former member');
	});

	it('decodes delivered_because=announcement on unified and snoozed Inbox items and drops unknown reasons', async () => {
		const api = createHttpInboxApi({
			http: {
				read: vi.fn().mockResolvedValue(
					ok({
						items: [
							{
								ref: 'off-1:msg:ann-open',
								source: 'mailbox',
								kind: 'question',
								delivered_because: 'announcement',
								summary: 'Release ready for review',
								state: 'open',
								dismissable: true,
								actions: []
							},
							{
								ref: 'off-1:msg:unknown-reason',
								source: 'mailbox',
								kind: 'question',
								delivered_because: 'future_reason',
								summary: 'Plain message with unknown delivery reason',
								state: 'open',
								dismissable: true,
								actions: []
							}
						]
					})
				),
				submit: vi.fn().mockResolvedValue(
					ok({
						items: [
							{
								id: 'ann-snoozed',
								conversation_id: 'c-general',
								from_member_id: 'm-1',
								from_display_name: 'Ada',
								kind: 'announcement',
								delivered_because: 'announcement',
								reason: 'ready_for_review',
								subject: 'Snoozed announcement',
								state: 'snoozed',
								snoozed_until: '2026-12-05T10:00:00Z'
							}
						]
					})
				)
			}
		});

		const items = await api.list(ORG);
		const openAnn = items.find((i) => i.id === 'off-1:msg:ann-open')!;
		const unknownItem = items.find((i) => i.id === 'off-1:msg:unknown-reason')!;
		const snoozedAnn = items.find((i) => i.snoozedChatMessageId === 'ann-snoozed')!;

		expect(openAnn).toMatchObject({
			source: 'Chat announcement',
			delivered_because: 'announcement'
		});
		expect(unknownItem.source).toBe('Chat message');
		expect(unknownItem.delivered_because).toBeUndefined();
		expect(snoozedAnn).toMatchObject({
			source: 'Chat announcement',
			delivered_because: 'announcement',
			state: 'snoozed'
		});
	});
});
