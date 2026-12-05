import { describe, expect, it } from 'vitest';
import {
	run,
	byId,
	channelNamed,
	conv,
	ctxAs,
	fresh,
	kaiAsk,
	miraApproval,
	minutesAfter,
	NOW,
	org
} from './testkit';
import { messageRows } from './row-data';
import { tick } from './testing/chat-engine';
import {
	acceptedWords,
	activityRows,
	answerWords,
	applyChannel,
	applyMention,
	appOnly,
	channelAt,
	channelOptions,
	chatContext,
	chatHref,
	collapse,
	composerState,
	conversationView,
	deadlineWords,
	foldedWords,
	inMainTimeline,
	locate,
	mentionAt,
	nameOf,
	nonMemberView,
	mentionOptions,
	mentionsOf,
	needsYou,
	othersThan,
	parseChatLocation,
	parseSearch,
	parseSlash,
	remindDelay,
	repliesTo,
	searchMessages,
	sidebar,
	slashSuggestions,
	threadsOf,
	titleOf,
	turnInto,
	typingWords,
	unreadIn,
	wakesFor,
	PRESENCE_WORD,
	waitingFor
} from './model';

const ctx = ctxAs();

describe('CHAT-1 · the sidebar', () => {
	const bar = sidebar(fresh(), ctx);
	it('CHAT-1 · Needs you holds the asks and hand-offs for the owner, newest first', () => {
		expect(bar.needsYou.map((m) => m.kind)).toEqual(['request', 'request']);
		expect(bar.needsYou.map((m) => m.from)).toEqual(['mira', 'kai']);
		expect(bar.needsYou.every((m) => m.addressed_to === 'you')).toBe(true);
	});
	it('CHAT-1 · Mentions holds the messages that mention the owner', () => {
		expect(bar.mentions.map((m) => m.from)).toEqual(['juno']);
	});
	it('CHAT-1 · Threads holds the threads the owner is in, with the newest activity first', () => {
		const s = fresh();
		// The owner started none and replied in none: only a thread that mentions them counts.
		expect(threadsOf(s, ctx)).toEqual([]);
		const r = run(s, {
			method: 'msg.send',
			conversation_id: 'c-release-v1',
			thread_root_id: s.messages.find((m) => m.body.startsWith('@sam your part'))!.id,
			kind: 'msg',
			body: 'Looks good.'
		});
		const threads = threadsOf(r.state, ctx);
		expect(threads).toHaveLength(1);
		expect(threads[0]).toMatchObject({ replies: 4, new_replies: 3 });
		expect(
			threadsOf(
				run(r.state, { method: 'chat.mark_read', conversation_id: 'c-release-v1' }).state,
				ctx
			)[0].new_replies
		).toBe(0);
	});
	it('CHAT-1 · channels are A–Z and DMs show the status of the other member', () => {
		expect(bar.channels.map((c) => c.title)).toEqual([
			'#atlas',
			'#beacon',
			'#design',
			'#engineering',
			'#general',
			'#onboarding-kit',
			'#people',
			'#platform',
			'#release-v1',
			'#scratchpad',
			'#web'
		]);
		const status = Object.fromEntries(
			bar.dms.filter((d) => d.other).map((d) => [d.other!.name, d.presence])
		);
		expect(status).toMatchObject({
			'Sam Okafor': 'working',
			'Inês Duarte': 'available',
			'Pax Moreau': 'paused',
			'Avery Stone': undefined
		});
		expect(bar.dms.find((d) => d.conversation.kind === 'group_dm')?.title).toBe(
			'Sam Okafor, Noor Haddad'
		);
	});
	it('CHAT-1 · unread counts leave out your own messages, and a mark-as-read clears them', () => {
		let s = fresh();
		const before = unreadIn(s, ctx, conv(s, 'c-general'));
		expect(before.unread).toBeGreaterThan(0);
		expect(before.mentions).toBe(1);
		s = run(s, { method: 'chat.mark_read', conversation_id: 'c-general' }).state;
		expect(unreadIn(s, ctx, conv(s, 'c-general'))).toEqual({ unread: 0, mentions: 0 });
		expect(unreadIn(s, ctx, conv(s, 'c-dm-sam'))).toEqual({ unread: 0, mentions: 0 });
	});
	it('CHAT-1 · titles: a channel, the other member of a DM, the members of a group', () => {
		const s = fresh();
		expect(titleOf(conv(s, 'c-general'), ctx, 'you')).toBe('#general');
		expect(titleOf(conv(s, 'c-dm-ines'), ctx, 'you')).toBe('Inês Duarte');
		expect(titleOf(conv(s, 'c-group'), ctx, 'you')).toBe('Sam Okafor, Noor Haddad');
	});
});

describe("CHAT-3 · DMs show each member's status", () => {
	it('CHAT-3 · an agent without an office presence word shows none, never Offline', () => {
		const s = fresh();
		const row = (id: string) =>
			sidebar({ ...s, presence: {} }, ctx).dms.find((d) => d.conversation.id === id)!;
		expect(row('c-dm-sam').presence).toBeUndefined();
		expect(row('c-dm-avery').presence).toBeUndefined();
	});
});

describe('CHAT-5 · answering clears Needs you', () => {
	it('CHAT-5 · the card says who answered and the ask leaves Needs you', () => {
		const s = fresh();
		const r = run(s, { method: 'chat.answer', ask_id: kaiAsk(s).id, option_id: 'no' }).state;
		expect(needsYou(r, ctx).map((m) => m.id)).toEqual(
			needsYou(s, ctx)
				.filter((m) => m.id !== kaiAsk(s).id)
				.map((m) => m.id)
		);
		expect(answerWords(byId(r, kaiAsk(s).id), ctx)).toBe(
			'Answered by Alex Kim: No, allow (default)'
		);
		expect(answerWords(kaiAsk(s), ctx)).toBeUndefined();
	});
	it('CHAT-5 · a hand-off for the owner is in Needs you until accepted', () => {
		let s = fresh();
		const h = run(
			s,
			{
				method: 'msg.send',
				conversation_id: 'c-dm-sam',
				kind: 'handoff',
				body: 'Yours.',
				addressed_to: 'you'
			},
			ctxAs('sam', 'agent')
		);
		s = h.state;
		expect(needsYou(s, ctx).some((m) => m.id === h.accepted.id)).toBe(true);
		s = run(s, { method: 'chat.accept_handoff', message_id: h.accepted.id! }).state;
		expect(needsYou(s, ctx).some((m) => m.id === h.accepted.id)).toBe(false);
	});
	it('CHAT-5 · the card says how long it has waited', () => {
		expect(waitingFor(kaiAsk(fresh()), NOW)).toBe('Waiting 12 min');
	});
});

describe('CHAT-6 · an ask with a default shows its deadline', () => {
	const clock = (iso: string) => iso.slice(11, 16);
	it('CHAT-6 · before the deadline the card shows when the default applies', () => {
		const w = deadlineWords(kaiAsk(fresh()), NOW, clock)!;
		expect(w.applied).toBe(false);
		expect(w.text).toBe(
			'If no answer by 14:00, the default applies: No, allow (default). (2 h left)'
		);
	});
	it('CHAT-6 · when the default is applied the card says so', () => {
		const later = tick(fresh(), minutesAfter(NOW, 130));
		const w = deadlineWords(byId(later, kaiAsk(fresh()).id), minutesAfter(NOW, 130), clock)!;
		expect(w).toEqual({
			applied: true,
			text: 'No answer by 14:00: the default was applied (No, allow (default)).'
		});
		expect(answerWords(byId(later, kaiAsk(fresh()).id), ctx)).toContain('Answered by the default');
		expect(needsYou(later, ctx).some((m) => m.id === kaiAsk(fresh()).id)).toBe(false);
	});
	it('CHAT-6 · an ask without a default, or one that was answered, shows no deadline', () => {
		expect(deadlineWords(miraApproval(fresh()), NOW, clock)).toBeUndefined();
		const answered = run(fresh(), {
			method: 'chat.answer',
			ask_id: kaiAsk(fresh()).id,
			option_id: 'yes'
		}).state;
		expect(deadlineWords(byId(answered, kaiAsk(fresh()).id), NOW, clock)).toBeUndefined();
	});
});

describe('CHAT-7 · the composer says when a message wakes an agent', () => {
	it('CHAT-7 · an available agent needs no wake note, and reading as the owner is read-only', () => {
		const s = fresh();
		const c = composerState(s, ctx, conv(s, 'c-dm-ines'), true);
		expect(c).toEqual({
			canWrite: true,
			wakes: []
		});
		expect(composerState(s, ctx, conv(s, 'c-dm-sam'), true)).toEqual({ canWrite: true, wakes: [] });
		expect(composerState(s, ctx, conv(s, 'c-dm-sam-noor'), true)).toEqual({
			canWrite: false,
			note: 'Reading as the owner. To weigh in, message Sam Okafor.',
			wakes: []
		});
	});
	it('CHAT-7 · a paused agent says it will not read the message', () => {
		const s = fresh();
		expect(composerState(s, ctx, conv(s, 'c-dm-pax'), true).note).toBe(
			'Pax Moreau is paused and will not read this until resumed.'
		);
	});
	it('CHAT-7 · a mention of an asleep agent in a channel says who it would wake', () => {
		const s = fresh();
		expect(wakesFor(s, ctx, conv(s, 'c-general'), 'hey @ines and @sam')).toEqual(['ines']);
		expect(wakesFor(s, ctx, conv(s, 'c-general'), 'hello')).toEqual([]);
	});
	it('CHAT-7 · a typing indicator shows while the agent works', () => {
		const r = run(fresh(), {
			method: 'msg.send',
			conversation_id: 'c-dm-ines',
			kind: 'msg',
			body: 'hello'
		}).state;
		expect(typingWords(r.typing, ctx, 'c-dm-ines', NOW)).toBe('Inês Duarte is typing…');
		expect(typingWords(r.typing, ctx, 'c-dm-sam', NOW)).toBeUndefined();
		expect(typingWords(r.typing, ctx, 'c-dm-ines', minutesAfter(NOW, 1))).toBeUndefined();
		const two = [
			...r.typing,
			{ conversation_id: 'c-dm-ines', member_id: 'sam', until: minutesAfter(NOW, 1) }
		];
		expect(typingWords(two, ctx, 'c-dm-ines', NOW)).toBe('Inês Duarte and Sam Okafor are typing…');
	});
	it('states: the office is not running, an archived channel, an offboarded recipient', () => {
		const s = fresh();
		expect(composerState(s, ctx, conv(s, 'c-general'), false)).toMatchObject({
			canWrite: false,
			note: "The office isn't running. Restart it from Offices."
		});
		expect(
			composerState(
				{
					...s,
					conversations: s.conversations.map((c) =>
						c.id === 'c-release-v1' ? { ...c, archived: true } : c
					)
				},
				ctx,
				{ ...conv(s, 'c-release-v1'), archived: true },
				true
			).note
		).toBe('#release-v1 is archived.');
		const gone = {
			...ctx,
			members: ctx.members.map((m) => (m.id === 'sam' ? { ...m, former: true } : m))
		};
		expect(composerState(s, gone, conv(s, 'c-dm-sam'), true)).toMatchObject({
			canWrite: false,
			note: 'Sam Okafor was offboarded.'
		});
	});
});

describe('CHAT-9 · slash commands and Turn into…', () => {
	it('CHAT-9 · /bug /request /task /status /wake /remind parse', () => {
		expect(parseSlash('/bug the list is empty')).toMatchObject({
			ok: true,
			name: 'bug',
			rest: 'the list is empty'
		});
		expect(parseSlash('/request dark mode')).toMatchObject({
			ok: true,
			name: 'request',
			rest: 'dark mode'
		});
		expect(parseSlash('/task @sam write the docs')).toMatchObject({
			ok: true,
			name: 'task',
			handle: 'sam',
			rest: 'write the docs'
		});
		expect(parseSlash('/status atlas')).toMatchObject({ ok: true, name: 'status', rest: 'atlas' });
		expect(parseSlash('/status')).toMatchObject({ ok: true, name: 'status', rest: '' });
		expect(parseSlash('/wake @ines')).toMatchObject({ ok: true, name: 'wake', handle: 'ines' });
		expect(parseSlash('/remind in 2h check the build')).toMatchObject({
			ok: true,
			name: 'remind',
			rest: 'in 2h check the build'
		});
	});
	it('CHAT-9 · a command that is missing something says what', () => {
		expect(parseSlash('/task')).toMatchObject({ ok: true, name: 'task', rest: '' });
		expect(parseSlash('/task ship header')).toMatchObject({
			ok: true,
			name: 'task',
			rest: 'ship header'
		});
		expect(parseSlash('/ask')).toMatchObject({
			ok: false,
			message: 'Say which agent to ask: /ask @agent [question]'
		});
		expect(parseSlash('/ask @sam ship it?')).toMatchObject({
			ok: true,
			name: 'ask',
			handle: 'sam',
			rest: 'ship it?'
		});
		expect(parseSlash('/files')).toMatchObject({ ok: true, name: 'files', rest: '' });
		expect(parseSlash('/wake')).toMatchObject({ ok: false });
		expect(parseSlash('/bgu the list')).toMatchObject({
			ok: false,
			message: 'No command /bgu. Did you mean /bug?'
		});
		expect(parseSlash('not a command')).toBeUndefined();
		// A leading /word is reserved for commands; paths with further slashes remain ordinary text.
		expect(parseSlash('/tmp is full again')).toEqual({
			ok: false,
			unknown: true,
			message: 'No command /tmp.'
		});
		expect(parseSlash('/etc/hosts has the wrong entry')).toBeUndefined();
		expect(parseSlash('/nope')).toEqual({ ok: false, unknown: true, message: 'No command /nope.' });
		expect(parseSlash('http://example.com')).toBeUndefined();
	});
	it('CHAT-9 BUG-45d · commands ignore case without trimming leading whitespace', () => {
		expect(parseSlash('/BuG Case-sensitive Title')).toMatchObject({
			ok: true,
			name: 'bug',
			rest: 'Case-sensitive Title'
		});
		expect(parseSlash('/TASK @SaM Keep Argument Case')).toMatchObject({
			ok: true,
			name: 'task',
			handle: 'sam',
			rest: 'Keep Argument Case'
		});
		expect(parseSlash(' /bug plain text')).toBeUndefined();
		expect(parseSlash('\t/status')).toBeUndefined();
		// A command token ends at whitespace/end; paths and punctuation stay literal.
		for (const text of ['/etc/hosts has the wrong entry', '/tmp,', '/tmp.', '/'])
			expect(parseSlash(text)).toBeUndefined();
	});
	it('CHAT-9 BUG-45d · unknown words with uppercase letters, digits and hyphens offer literal sending', () => {
		for (const word of ['Frobnicate', 'deploy2', 'ship-now']) {
			expect(parseSlash(`/${word} now`)).toMatchObject({
				ok: false,
				unknown: true,
				message: `No command /${word}.`
			});
		}
		expect(parseSlash('/BGU now')).toMatchObject({
			ok: false,
			unknown: true,
			message: 'No command /BGU. Did you mean /bug?'
		});
		expect(parseSlash('/wake')).toMatchObject({ ok: false });
		expect(parseSlash('/wake')).not.toHaveProperty('unknown');
	});
	it('CHAT-9 · commands complete while typing, and a reminder reads its delay', () => {
		expect(slashSuggestions('/').map((c) => c.name)).toEqual([
			'task',
			'ask',
			'files',
			'bug',
			'request',
			'status',
			'wake',
			'remind'
		]);
		expect(slashSuggestions('/re').map((c) => c.name)).toEqual(['request', 'remind']);
		expect(slashSuggestions('/f').map((c) => c.name)).toEqual(['files']);
		expect(slashSuggestions('/bug x')).toEqual([]);
		expect(remindDelay('in 30m look at this')).toEqual({ ms: 1_800_000, what: 'look at this' });
		expect(remindDelay('in 2 h')).toEqual({ ms: 7_200_000, what: '' });
		expect(remindDelay('tomorrow')).toBeUndefined();
	});
	it('CHAT-9 · Turn into… prefills the form from the message', () => {
		const m = byId(fresh(), kaiAsk(fresh()).id);
		const bug = turnInto(
			{ ...m, body: '@sam the export button does nothing on **Safari**. Any idea?' },
			'bug'
		);
		expect(bug.title).toBe('the export button does nothing on Safari.');
		expect(bug.body).toContain('Safari');
		expect(turnInto({ ...m, body: 'x'.repeat(200) }, 'task').title).toHaveLength(80);
	});
});

describe("CHAT-18 · hand-off states and a person's status as a word", () => {
	const clock = (iso: string) => iso.slice(11, 16);
	it('CHAT-18 · an accepted hand-off reads "Accepted by <name> · <time>" for everyone', () => {
		const s = fresh();
		const accepted = s.messages.find((m) => m.kind === 'handoff' && m.accepted_by)!;
		expect(acceptedWords(accepted, ctx, clock)).toBe(
			`Accepted by Noor Haddad · ${clock(accepted.accepted_at!)}`
		);
		expect(
			acceptedWords(
				s.messages.find((m) => m.kind === 'handoff' && !m.accepted_by)!,
				ctx,
				clock
			)
		).toBeUndefined();
		expect(acceptedWords(kaiAsk(s), ctx, clock)).toBeUndefined();
		expect(acceptedWords({ ...accepted, accepted_at: undefined }, ctx, clock)).toBe(
			'Accepted by Noor Haddad'
		);
	});
	it('CHAT-18 · a DM with an agent shows its presence word while a person has no speculative presence', () => {
		const dms = sidebar(fresh(), ctx).dms;
		const row = (id: string) => dms.find((d) => d.conversation.id === id)!;
		expect(row('c-dm-avery').presence).toBeUndefined();
		expect(PRESENCE_WORD[row('c-dm-sam').presence!]).toBe('Working');
		expect(PRESENCE_WORD[row('c-dm-ines').presence!]).toBe('Available');
	});
});

describe('CHAT-10 · the announcement summary', () => {
	it('CHAT-10 · the thread under the last announcement says how many more updates came', () => {
		const s = fresh();
		const root = s.messages.find(
			(m) => m.kind === 'announcement' && m.body.startsWith('Ready for review')
		)!;
		expect(foldedWords(s, ctx, root.id)).toBe('Sam Okafor posted 3 more updates');
		expect(foldedWords(s, ctx, kaiAsk(s).id)).toBeUndefined();
	});
});

describe('T-A683 · thread replies in the main timeline', () => {
	it('hides thread-only replies from main timeline across channels, DMs, and group DMs while keeping parent reply counts', () => {
		const s = fresh();
		const channel = conv(s, 'c-release-v1');
		const dm = s.conversations.find((c) => c.kind === 'dm')!;
		const groupDm = s.conversations.find((c) => c.kind === 'group_dm')!;
		const channelReply = s.messages.find(
			(m) => m.thread_root_id && !m.also_in_channel && m.conversation_id === channel.id
		)!;
		const dmRoot = s.messages.find((m) => m.conversation_id === dm.id && !m.thread_root_id)!;
		const groupRoot = s.messages.find(
			(m) => m.conversation_id === groupDm.id && !m.thread_root_id
		)!;
		const dmReply = {
			...channelReply,
			id: 'dm-thread-only',
			conversation_id: dm.id,
			thread_root_id: dmRoot.id,
			also_in_channel: undefined
		};
		const groupReply = {
			...channelReply,
			id: 'group-thread-only',
			conversation_id: groupDm.id,
			thread_root_id: groupRoot.id,
			also_in_channel: false
		};
		s.messages.push(dmReply, groupReply);

		expect(inMainTimeline(channelReply, channel)).toBe(false);
		expect(inMainTimeline(dmReply, dm)).toBe(false);
		expect(inMainTimeline(groupReply, groupDm)).toBe(false);
		expect(conversationView(s, ctx, channel.id).shown).not.toContainEqual(channelReply);
		expect(conversationView(s, ctx, dm.id).shown).not.toContainEqual(dmReply);
		expect(conversationView(s, ctx, groupDm.id).shown).not.toContainEqual(groupReply);

		// Parent messages remain in the main timeline with their thread replies indexed for the reply pill.
		expect(conversationView(s, ctx, dm.id).shown).toContainEqual(dmRoot);
		expect(conversationView(s, ctx, groupDm.id).shown).toContainEqual(groupRoot);
		const rows = messageRows(s, ctx);
		expect(rows.forMessage(dmRoot).replies).toContainEqual(dmReply);
		expect(rows.forMessage(groupRoot).replies).toContainEqual(groupReply);
		expect(repliesTo(s, dmRoot.id)).toContainEqual(dmReply);
		expect(repliesTo(s, groupRoot.id)).toContainEqual(groupReply);
	});

	it('shows also_in_channel thread replies in both main timeline and thread across channels, DMs, and group DMs', () => {
		const s = fresh();
		const channel = conv(s, 'c-release-v1');
		const dm = s.conversations.find((c) => c.kind === 'dm')!;
		const groupDm = s.conversations.find((c) => c.kind === 'group_dm')!;
		const channelMirrored = s.messages.find(
			(m) => m.thread_root_id && m.also_in_channel && m.conversation_id === channel.id
		)!;
		const dmRoot = s.messages.find((m) => m.conversation_id === dm.id && !m.thread_root_id)!;
		const groupRoot = s.messages.find(
			(m) => m.conversation_id === groupDm.id && !m.thread_root_id
		)!;
		const dmMirrored = {
			...channelMirrored,
			id: 'dm-mirrored',
			conversation_id: dm.id,
			thread_root_id: dmRoot.id,
			also_in_channel: true
		};
		const groupMirrored = {
			...channelMirrored,
			id: 'group-mirrored',
			conversation_id: groupDm.id,
			thread_root_id: groupRoot.id,
			also_in_channel: true
		};
		s.messages.push(dmMirrored, groupMirrored);

		for (const [msg, c, root] of [
			[channelMirrored, channel, byId(s, channelMirrored.thread_root_id!)],
			[dmMirrored, dm, dmRoot],
			[groupMirrored, groupDm, groupRoot]
		] as const) {
			expect(inMainTimeline(msg, c)).toBe(true);
			expect(conversationView(s, ctx, c.id).shown).toContainEqual(msg);
			expect(repliesTo(s, root.id)).toContainEqual(msg);
		}
	});

	it('filters pending optimistic thread replies consistently for channels, DMs, and group DMs', () => {
		const s = fresh();
		const cases = [
			conv(s, 'c-release-v1'),
			s.conversations.find((c) => c.kind === 'dm')!,
			s.conversations.find((c) => c.kind === 'group_dm')!
		];
		for (const c of cases) {
			expect(inMainTimeline({ conversation_id: c.id }, c)).toBe(true);
			expect(inMainTimeline({ conversation_id: c.id, thread_root_id: 'root-1' }, c)).toBe(false);
			expect(
				inMainTimeline(
					{ conversation_id: c.id, thread_root_id: 'root-1', also_in_channel: true },
					c
				)
			).toBe(true);
		}
	});
});

describe('CHAT-11 · mute and digest', () => {
	const muted = (mode: 'muted' | 'digest') =>
		run(fresh(), { method: 'chat.mute', conversation_id: 'c-general', member_id: 'sam', mode })
			.state;
	it("CHAT-11 · a muted agent's messages leave the conversation and the unread count", () => {
		const before = fresh();
		const s = muted('muted');
		const view = conversationView(s, ctx, 'c-general');
		expect(view.shown.some((m) => m.from === 'sam')).toBe(false);
		expect(view.muted.every((m) => m.from === 'sam')).toBe(true);
		expect(view.muted.length).toBeGreaterThan(0);
		expect(unreadIn(s, ctx, conv(s, 'c-general')).unread).toBeLessThan(
			unreadIn(before, ctx, conv(before, 'c-general')).unread
		);
	});
	it("CHAT-11 · a digest agent's messages collapse into one digest row", () => {
		const view = conversationView(muted('digest'), ctx, 'c-general');
		expect(view.shown.some((m) => m.from === 'sam')).toBe(false);
		expect(view.digests).toHaveLength(1);
		expect(view.digests[0].member_id).toBe('sam');
	});
	it('CHAT-11 · muted messages still appear in Activity', () => {
		const s = muted('muted');
		const rows = activityRows(s, ctx);
		expect(rows).toHaveLength(s.messages.length);
		expect(
			rows
				.filter((r) => r.message.from === 'sam' && r.message.conversation_id === 'c-general')
				.every((r) => r.muted)
		).toBe(true);
	});
	it('CHAT-11 · an ask that is waiting for the owner is never muted away', () => {
		let s = fresh();
		s = run(s, {
			method: 'chat.mute',
			conversation_id: channelNamed(s, 'atlas').id,
			member_id: 'kai',
			mode: 'muted'
		}).state;
		expect(
			conversationView(s, ctx, channelNamed(s, 'atlas').id).shown.some((m) => m.id === kaiAsk(s).id)
		).toBe(true);
		expect(needsYou(s, ctx).some((m) => m.id === kaiAsk(s).id)).toBe(true);
	});
	it('CHAT-11 · muting is per agent per conversation', () => {
		const view = conversationView(muted('muted'), ctx, 'c-release-v1');
		expect(view.muted).toEqual([]);
		expect(view.shown.some((m) => m.from === 'sam')).toBe(true);
	});
});

describe('CHAT-12 · reading as the owner', () => {
	it('CHAT-12 · a conversation the owner is not in is listed apart and marked', () => {
		const bar = sidebar(fresh(), ctx);
		expect(bar.asOwner.map((r) => r.title).sort()).toEqual(
			['#design-crit', 'Sam Okafor, Noor Haddad'].sort()
		);
		expect(bar.asOwner.every((r) => r.readingAsOwner)).toBe(true);
		expect(bar.channels.concat(bar.dms).every((r) => !r.readingAsOwner)).toBe(true);
	});
});

describe('CHAT-13 · search', () => {
	const s = fresh();
	const find = (q: string) => searchMessages(s, ctx, parseSearch(q));
	it('CHAT-13 · filters parse like Slack', () => {
		expect(parseSearch('from:@ada in:#agentic-org has:ask budget plan')).toEqual({
			text: 'budget plan',
			from: 'ada',
			in: 'agentic-org',
			has: 'ask'
		});
		expect(parseSearch('kind:ask before:2026-11-08 after:2026-11-01 member:@sam')).toMatchObject({
			kind: 'request',
			before: '2026-11-08',
			after: '2026-11-01',
			member: 'sam'
		});
		expect(parseSearch('plain words from:')).toEqual({ text: 'plain words from:' });
	});
	it('CHAT-13 · by text', () => {
		expect(find('release notes').map((m) => m.from)).toEqual(['mira']);
		expect(find('CREATE-ORG').length).toBeGreaterThan(2);
		const hits = find('create-org');
		expect(hits.map((m) => m.created_at)).toEqual(
			hits
				.map((m) => m.created_at)
				.sort()
				.reverse()
		);
		expect(find('Inês')).toEqual([]);
		expect(find('ines duarte')).toEqual([]);
	});
	it('CHAT-13 · by member and by sender', () => {
		expect(find('from:@kai').every((m) => m.from === 'kai')).toBe(true);
		expect(find('from:@kai').length).toBeGreaterThan(1);
		expect(find('member:@sam').some((m) => m.addressed_to === 'sam')).toBe(true);
		expect(find('from:@nobody')).toEqual([]);
	});
	it('CHAT-13 · by channel', () => {
		expect(find('in:#atlas').every((m) => m.conversation_id === channelNamed(s, 'atlas').id)).toBe(
			true
		);
		expect(find('in:#atlas')).toHaveLength(2);
		expect(find('in:#release-v1 from:@kai')).toHaveLength(2);
	});
	it('CHAT-13 · by kind', () => {
		expect(find('has:ask').every((m) => m.kind === 'request')).toBe(true);
		expect(find('kind:announcement').every((m) => m.kind === 'announcement')).toBe(true);
		expect(find('has:ask in:#atlas')).toHaveLength(2);
		expect(find('kind:handoff')).toHaveLength(2);
		expect(find('has:thread').length).toBe(2);
	});
	it('CHAT-13 · by date', () => {
		expect(
			find('after:2026-11-08T11:30:00Z').every((m) => m.created_at >= '2026-11-08T11:30:00.000Z')
		).toBe(true);
		expect(
			find('before:2026-11-08T11:30:00Z').every((m) => m.created_at < '2026-11-08T11:30:00.000Z')
		).toBe(true);
		expect(
			find('before:2026-11-08T11:30:00Z').length + find('after:2026-11-08T11:30:00Z').length
		).toBe(s.messages.length);
	});
	it('CHAT-13 · search finds only what the owner may read', () => {
		expect(searchMessages(s, ctx, parseSearch('settings page'))).toHaveLength(1);
		expect(searchMessages(s, ctxAs('kai', 'agent'), parseSearch('settings page'))).toEqual([]);
	});
});

describe('CHAT-14 · composing and long messages', () => {
	it("CHAT-14 · @ completes by display name to the member's handle", () => {
		const s = fresh();
		const c = conv(s, 'c-general');
		expect(mentionAt('hi @ha', 6)).toEqual({ start: 3, query: 'ha' });
		expect(mentionAt('hi @', 4)).toEqual({ start: 3, query: '' });
		expect(mentionAt('mail a@b', 8)).toBeUndefined();
		expect(mentionOptions(ctx, c, 'weiss').map((o) => o.handle)).toEqual(['hana-weiss']);
		expect(mentionOptions(ctx, c, 'Ok').map((o) => o.handle)).toEqual(['sam']);
		expect(mentionOptions(ctx, c, 'ine').map((o) => o.handle)).toEqual(['ines']);
		expect(mentionOptions(ctx, c, 'ine')[0].name).toBe('Inês Duarte');
		expect(mentionOptions(ctx, c, 'he')[0]).toMatchObject({ handle: 'here', kind: 'here' });
		expect(mentionOptions(ctx, conv(s, 'c-dm-sam'), 'he').some((o) => o.handle === 'here')).toBe(
			false
		);
		const at = mentionAt('hi @sa', 6)!;
		expect(applyMention('hi @sa', at, 6, 'sam')).toEqual({ text: 'hi @sam ', caret: 8 });
	});
	it('T-A774 · @ lists conversation members first, @here in channels, and agents-only after /ask @', () => {
		const s = fresh();
		const c = conv(s, 'c-release-v1');
		const all = mentionOptions(ctx, c, '');
		expect(all[0]).toMatchObject({ handle: 'here', kind: 'here' });
		expect(all.slice(1, 4).map((o) => o.handle)).toEqual(['avery-stone', 'kai', 'sam']);
		expect(all.slice(1, 4).every((o) => o.inConversation)).toBe(true);
		expect(all.slice(4).every((o) => o.inConversation === false)).toBe(true);

		expect(mentionAt('/ask @', 6)).toEqual({ start: 5, query: '', agentsOnly: true });
		expect(mentionAt('/ask @', 6, false)).toEqual({ start: 5, query: '' });
		const askAgents = mentionOptions(ctx, c, '', { agentsOnly: true });
		expect(askAgents.some((o) => o.handle === 'here')).toBe(false);
		expect(askAgents.every((o) => o.kind === 'agent')).toBe(true);
		expect(askAgents.slice(0, 2).map((o) => o.handle)).toEqual(['kai', 'sam']);
	});
	it('T-A774 · # completes channels with same project first and prefix matches before substrings', () => {
		const s = fresh();
		const atlas = channelNamed(s, 'atlas');
		expect(channelAt('check #rel', 10)).toEqual({ start: 6, query: 'rel' });
		expect(channelAt('foo#rel', 7)).toBeUndefined();
		const hits = channelOptions(s.conversations, atlas, '');
		expect(hits[0].name).toBe('atlas');
		const rel = channelOptions(s.conversations, atlas, 'rel');
		expect(rel.map((c) => c.name)).toEqual(['release-v1']);
		expect(applyChannel('check #rel', { start: 6, query: 'rel' }, 10, 'release-v1')).toEqual({
			text: 'check #release-v1 ',
			caret: 18
		});
	});
	it('CHAT-14 · more than 15 lines collapses behind Show more', () => {
		const long = Array.from({ length: 20 }, (_, i) => `l${i}`).join('\n');
		expect(collapse(long)).toEqual({ shown: long.split('\n').slice(0, 15).join('\n'), hidden: 5 });
		expect(collapse('short\ntext')).toEqual({ shown: 'short\ntext', hidden: 0 });
		expect(collapse(Array.from({ length: 15 }, () => 'x').join('\n')).hidden).toBe(0);
		const sample = fresh().messages.find(
			(m) => m.from === 'avery' && m.body.startsWith('Plan for')
		)!;
		expect(collapse(sample.body).hidden).toBe(6);
	});
});

describe('CHAT-15 · Activity message rows open the message in Chat', () => {
	it('CHAT-15 · a row links to its conversation and message, and the link finds them', () => {
		const s = fresh();
		const row = activityRows(s, ctx).find((r) => r.message.id === kaiAsk(s).id)!;
		expect(row.href).toBe(chatHref(kaiAsk(s)));
		expect(row.href).toMatch(/^\/chat\?c=[^&]+&m=[^&]+$/);
		const loc = parseChatLocation(row.href.split('?')[1]);
		expect(locate(s, loc)).toMatchObject({
			conversation: { id: channelNamed(s, 'atlas').id },
			message: { id: kaiAsk(s).id }
		});
	});
	it('CHAT-15 · a thread reply opens its thread; a missing message falls back to the conversation', () => {
		const s = fresh();
		const reply = s.messages.find((m) => m.thread_root_id)!;
		expect(locate(s, { message: reply.id }).thread?.id).toBe(reply.thread_root_id);
		expect(locate(s, { conversation: 'c-general', message: 'gone' }).conversation?.id).toBe(
			'c-general'
		);
		expect(locate(s, { conversation: 'nope' }).conversation).toBeUndefined();
		expect(parseChatLocation('')).toEqual({});
	});
	it('CHAT-15 · ids with odd characters are encoded in the link', () => {
		expect(chatHref({ id: 'a&b', conversation_id: 'c=d' })).toBe('/chat?c=c%3Dd&m=a%26b');
	});
});

describe('CHAT-17 · asks to the owner and approvals are app-only', () => {
	it('CHAT-17 · the card shows read-only, with Open in Agentic Org, on a bridge', () => {
		const s = fresh();
		expect(appOnly(kaiAsk(s), ctx)).toBe(true);
		expect(appOnly(miraApproval(s), ctx)).toBe(true);
		const handoff = s.messages.find((m) => m.kind === 'handoff')!;
		expect(appOnly({ ...handoff, addressed_to: 'you' }, ctx)).toBe(true);
		expect(appOnly(handoff, ctx)).toBe(false);
		const toAvery = { ...kaiAsk(s), addressed_to: 'avery' };
		expect(appOnly(toAvery, ctx)).toBe(false);
		expect(appOnly({ ...toAvery, approval: true }, ctx)).toBe(true);
	});
	it("CHAT-17 · a bridged message in the sample is the bridged person's, never the owner's", () => {
		const m = fresh().messages.find((x) => x.bridge)!;
		expect(m).toMatchObject({ from: 'leo', bridge: 'slack' });
		expect(m.from).not.toBe('you');
	});
});

describe('mentions of the owner', () => {
	it('@here in a channel the owner is in is a mention; a message from the owner is not', () => {
		const sam = ctxAs('sam', 'agent');
		const post = (s: ReturnType<typeof fresh>, body: string, c = sam) =>
			run(
				s,
				{
					method: 'msg.send',
					conversation_id: 'c-release-v1',
					kind: c.actor === 'you' ? 'msg' : 'announcement',
					reason: 'report',
					body
				},
				c
			).state;
		let s = post(fresh(), 'standup');
		expect(mentionsOf(s, ctx)).toHaveLength(1);
		s = post(s, '@here release at 5', ctxAs('kai', 'agent'));
		expect(mentionsOf(s, ctx)).toHaveLength(2);
		s = post(s, '@owner me', ctx);
		expect(mentionsOf(s, ctx)).toHaveLength(2);
	});
	it('the sample org has the owner under the handle owner', () => {
		expect(org.members.find((m) => m.owner)?.id).toBe('you');
		expect(ctx.members.find((m) => m.owner)?.handle).toBe('owner');
	});
});

describe('a channel the viewer is not in', () => {
	const s = fresh();
	const channel = channelNamed(s, 'design-crit');
	const member = ctxAs('sam');
	const asOwner = ctxAs('you');
	it('the owner sees the read-only banner and no Join', () => {
		expect(channel.members).not.toContain('you');
		expect(nonMemberView(asOwner, channel)).toEqual({ owner: true, action: 'none' });
		expect(composerState(s, asOwner, channel, true)).toMatchObject({
			canWrite: false,
			note: expect.stringMatching(/^Reading as the owner/)
		});
	});
	it('a plain member sees Join (or Request), never the owner banner, and cannot write', () => {
		expect(member.orgOwner).toBe('you');
		expect(channel.members).not.toContain('sam');
		const open = { ...channel, access: 'open' as const };
		expect(nonMemberView(member, open)).toEqual({ owner: false, action: 'join' });
		expect(composerState(s, member, open, true)).toEqual({
			canWrite: false,
			note: 'Join this channel to write here.',
			wakes: []
		});
		const invite = { ...channel, access: 'invite' as const };
		expect(nonMemberView(member, invite)).toEqual({ owner: false, action: 'request' });
		expect(composerState(s, member, invite, true).note).not.toMatch(/owner/i);
		expect(nonMemberView(member, { ...invite, invite_requests: ['sam'] })?.action).toBe(
			'requested'
		);
	});
	it('a member of the channel sees neither', () => {
		expect(nonMemberView(ctxAs('sam'), { ...channel, members: ['sam'] })).toBeUndefined();
	});
});

describe('offboarded directory members and blank ids (TASK-438)', () => {
	it('returns empty string for blank ids so AskCard without addressed_to does not say Former member', () => {
		expect(nameOf(ctx, '')).toBe('');
		expect(nameOf(ctx, '   ')).toBe('');
	});

	it('keeps former directory members readable in names/titles while excluding them from active pickers and DM replies', () => {
		const FORMER_UUID = '99153d0c-4e12-7c9b-915c-ab6f55197b4d';
		const withFormer = chatContext(org, {
			now: NOW,
			actor: 'you',
			directory: [
				{
					id: FORMER_UUID,
					kind: 'agent',
					name: 'Tess Admin',
					handle: 'tess-admin',
					former: true
				}
			]
		});
		const dm = {
			id: 'c-dm-former',
			kind: 'dm' as const,
			members: ['you', FORMER_UUID],
			created_at: NOW
		};
		const channel = {
			id: 'c-chan-former',
			kind: 'channel' as const,
			name: 'general',
			members: ['you', 'sam', FORMER_UUID],
			created_at: NOW
		};
		const state = fresh();
		expect(nameOf(withFormer, FORMER_UUID)).toBe('Tess Admin');
		expect(titleOf(dm, withFormer, 'you')).toBe('Tess Admin');
		expect(othersThan(withFormer.members, 'you').some((m) => m.id === FORMER_UUID)).toBe(false);
		expect(mentionOptions(withFormer, channel, 'tess').some((o) => o.handle === 'tess-admin')).toBe(
			false
		);
		expect(composerState(state, withFormer, dm, true)).toMatchObject({
			canWrite: false,
			note: 'Tess Admin was offboarded.'
		});
	});
});
