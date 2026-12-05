import { describe, expect, it } from 'vitest';
import type { ChatMessage, ChatState, Conversation } from '$lib/modules/messaging';
import { chatContext } from '$lib/modules/messaging';
import type { InboxItem } from '$lib/platform/workspace/inbox-types';
import type { OrgSnapshot } from '$lib/proto';
import {
	collectConversationFiles,
	resolveConversationHeaderMeta,
	resolveMemberRole
} from './chat-header-model';

const NOW = '2026-12-04T12:00:00Z';

const SNAPSHOT: OrgSnapshot = {
	position: { epoch: 1, seq: 1 },
	teams: [{ id: 't-eng', slug: 'engineering', name: 'Engineering', version: 1 }],
	members: [
		{ id: 'owner', kind: 'person', name: 'Vitor', owner: true, version: 1 },
		{
			id: 'kai',
			kind: 'agent',
			name: 'Kai',
			agent: {
				role: 'engineering_manager',
				title: 'Engineering Manager',
				runtime: 'claude_code',
				messaging_name: 'kai',
				status: 'active'
			},
			version: 1
		},
		{
			id: 'sam',
			kind: 'agent',
			name: 'Sam',
			agent: {
				role: 'backend_engineer',
				title: '',
				runtime: 'codex',
				messaging_name: 'sam',
				status: 'active'
			},
			version: 1
		},
		{
			id: 'avery',
			kind: 'person',
			name: 'Avery',
			title_in_team: 'Design Lead',
			version: 1
		}
	],
	projects: [
		{
			id: 'p-atlas',
			name: 'Atlas',
			description: 'Core storage engine and office sync.'
		},
		{
			id: 'p-empty',
			name: 'Beacon'
		}
	]
};

function makeState(conversations: Conversation[], messages: ChatMessage[] = []): ChatState {
	return {
		seq: 1,
		conversations,
		messages,
		mutes: [],
		read_at: {},
		presence: { kai: 'waiting_answer', sam: 'working' },
		external_sessions: {
			kai: {
				harness: 'codex',
				connected_office_id: 'off-1',
				connected_office_name: 'HQ',
				lease_state: 'active',
				lease_expires_at: '2026-12-05T12:00:00Z'
			}
		},
		typing: [],
		applied: {}
	};
}

describe('chat-header-model', () => {
	it('resolves member roles from agent title, title_in_team, or humanized role key', () => {
		expect(resolveMemberRole(SNAPSHOT.members[1])).toBe('Engineering Manager');
		expect(resolveMemberRole(SNAPSHOT.members[2])).toBe('Backend Engineer');
		expect(resolveMemberRole(SNAPSHOT.members[3])).toBe('Design Lead');
		expect(resolveMemberRole(SNAPSHOT.members[0])).toBe('Owner');
	});

	it('populates ProjectSummary.description and project link for auto project channels and omits gracefully for manual channels', () => {
		const ctx = chatContext(SNAPSHOT, { now: NOW, actor: 'owner' });
		const projectChannel: Conversation = {
			id: 'c-atlas',
			kind: 'channel',
			name: 'atlas',
			auto: { type: 'project', project_id: 'p-atlas' },
			members: ['owner', 'kai', 'sam'],
			created_at: NOW
		};
		const manualNoDesc: Conversation = {
			id: 'c-manual',
			kind: 'channel',
			name: 'random',
			members: ['owner', 'kai'],
			created_at: NOW
		};

		const projectMeta = resolveConversationHeaderMeta({
			view: { type: 'conversation', id: 'c-atlas' },
			searching: false,
			conversation: projectChannel,
			chatState: makeState([projectChannel]),
			ctx,
			snapshot: SNAPSHOT
		});
		expect(projectMeta.description).toBe('Core storage engine and office sync.');
		expect(projectMeta.projectLink).toEqual({
			id: 'p-atlas',
			name: 'Atlas',
			href: '/projects/p-atlas'
		});
		expect(projectMeta.membersLabel).toBe('3 members');

		const manualMeta = resolveConversationHeaderMeta({
			view: { type: 'conversation', id: 'c-manual' },
			searching: false,
			conversation: manualNoDesc,
			chatState: makeState([manualNoDesc]),
			ctx,
			snapshot: SNAPSHOT
		});
		expect(manualMeta.description).toBeUndefined();
		expect(manualMeta.projectLink).toBeUndefined();
		expect(manualMeta.membersLabel).toBe('2 members');
	});

	it('builds DM Role · Agent subtitle, external connection summary, and deduplicated pending requests counts', () => {
		const ctx = chatContext(SNAPSHOT, { now: NOW, actor: 'owner' });
		const dmKai: Conversation = {
			id: 'c-dm-kai',
			kind: 'dm',
			members: ['owner', 'kai'],
			created_at: NOW
		};
		const askHere: ChatMessage = {
			id: 'm-ask-here',
			conversation_id: 'c-dm-kai',
			from: 'kai',
			kind: 'request',
			body: 'Approve schema change?',
			addressed_to: 'owner',
			created_at: '2026-12-04T11:55:00Z'
		};
		const askOtherConv: ChatMessage = {
			id: 'm-ask-other',
			conversation_id: 'c-atlas',
			from: 'kai',
			kind: 'request',
			body: 'Ship storage patch?',
			addressed_to: 'owner',
			created_at: '2026-12-04T11:50:00Z'
		};
		const inboxItems: InboxItem[] = [
			{
				id: 'off-1:msg:m-ask-here',
				kind: 'question',
				source: 'Chat',
				title: 'Approve schema change?',
				who: { id: 'kai', name: 'Kai', kind: 'agent' },
				why: 'Needs your call',
				created_at: '2026-12-04T11:55:00Z',
				actions: ['reply'],
				open: { path: '/chat?m=m-ask-here', label: 'Open in Chat' },
				state: 'open'
			},
			{
				id: 'off-1:msg:m-ask-other',
				kind: 'question',
				source: 'Chat',
				title: 'Ship storage patch?',
				who: { id: 'kai', name: 'Kai', kind: 'agent' },
				why: 'Needs your call',
				created_at: '2026-12-04T11:50:00Z',
				actions: ['reply'],
				open: { path: '/chat?m=m-ask-other', label: 'Open in Chat' },
				state: 'open'
			},
			{
				id: 'run-approval-2',
				kind: 'approval',
				source: 'Run approval',
				title: 'Deploy staging',
				who: { id: 'kai', name: 'Kai', kind: 'agent' },
				why: 'Approval needed',
				created_at: '2026-12-04T11:40:00Z',
				actions: ['approve', 'deny'],
				state: 'open'
			},
			{
				id: 'handled-item',
				kind: 'approval',
				source: 'Run approval',
				title: 'Old approval',
				who: { id: 'kai', name: 'Kai', kind: 'agent' },
				why: 'Done',
				created_at: '2026-12-04T10:00:00Z',
				actions: [],
				state: 'handled'
			}
		];

		const meta = resolveConversationHeaderMeta({
			view: { type: 'conversation', id: 'c-dm-kai' },
			searching: false,
			conversation: dmKai,
			chatState: makeState([dmKai], [askHere, askOtherConv]),
			ctx,
			snapshot: SNAPSHOT,
			inboxItems
		});

		expect(meta.description).toBe('Engineering Manager · Agent');
		expect(meta.dmPeer?.connectionSummary).toBe('External · codex · HQ · active');
		expect(meta.dmRequests?.hereCount).toBe(1);
		expect(meta.dmRequests?.firstHereId).toBe('m-ask-here');
		expect(meta.dmRequests?.elsewhereCount).toBe(2);
		expect(meta.dmRequests?.hereLabel).toBe('1 request here');
		expect(meta.dmRequests?.elsewhereLabel).toBe('2 more in Inbox');
		expect(meta.dmRequests?.elsewhereHref).toBe('/inbox');
	});

	it('uses singular inbox item deep-link when exactly 1 request is elsewhere', () => {
		const ctx = chatContext(SNAPSHOT, { now: NOW, actor: 'owner' });
		const dmSam: Conversation = {
			id: 'c-dm-sam',
			kind: 'dm',
			members: ['owner', 'sam'],
			created_at: NOW
		};
		const inboxItems: InboxItem[] = [
			{
				id: 'item-42',
				kind: 'decision',
				source: 'Task question',
				title: 'Pick port range',
				who: { id: 'sam', name: 'Sam', kind: 'agent' },
				why: 'Blocked',
				created_at: NOW,
				actions: ['reply'],
				state: 'open'
			}
		];
		const meta = resolveConversationHeaderMeta({
			view: { type: 'conversation', id: 'c-dm-sam' },
			searching: false,
			conversation: dmSam,
			chatState: makeState([dmSam]),
			ctx,
			snapshot: SNAPSHOT,
			inboxItems
		});

		expect(meta.description).toBe('Backend Engineer · Agent');
		expect(meta.dmRequests?.hereCount).toBe(0);
		expect(meta.dmRequests?.elsewhereCount).toBe(1);
		expect(meta.dmRequests?.elsewhereLabel).toBe('1 request in Inbox');
		expect(meta.dmRequests?.elsewhereHref).toBe('/inbox?item=item-42');
	});

	it('collects canonical conversation files newest first including thread replies and answers', () => {
		const messages: ChatMessage[] = [
			{
				id: 'm-1',
				conversation_id: 'c-atlas',
				from: 'kai',
				kind: 'msg',
				body: 'Spec',
				created_at: '2026-12-04T10:00:00Z',
				attachment_meta: [
					{
						id: 'att-1',
						filename: 'spec.pdf',
						title: 'Spec',
						artifact_status: 'final',
						mime_type: 'application/pdf',
						byte_count: 2048,
						uploaded_by_employee_id: 'kai',
						created_at: '2026-12-04T10:00:00Z'
					}
				]
			},
			{
				id: 'm-2',
				conversation_id: 'c-atlas',
				thread_root_id: 'm-1',
				from: 'sam',
				kind: 'reply',
				body: 'Screenshot',
				created_at: '2026-12-04T11:00:00Z',
				attachment_meta: [
					{
						id: 'att-2',
						filename: 'screen.png',
						title: 'Screen',
						artifact_status: 'final',
						mime_type: 'image/png',
						byte_count: 4096,
						uploaded_by_employee_id: 'sam',
						created_at: '2026-12-04T11:00:00Z'
					}
				]
			},
			{
				id: 'm-other',
				conversation_id: 'c-other',
				from: 'sam',
				kind: 'msg',
				body: 'Other',
				created_at: '2026-12-04T11:30:00Z',
				attachment_meta: [
					{
						id: 'att-3',
						filename: 'ignore.txt',
						title: 'Ignore',
						artifact_status: 'final',
						mime_type: 'text/plain',
						byte_count: 12,
						uploaded_by_employee_id: 'sam',
						created_at: '2026-12-04T11:30:00Z'
					}
				]
			}
		];

		const files = collectConversationFiles(messages, 'c-atlas');
		expect(files.map((f) => f.attachment.id)).toEqual(['att-2', 'att-1']);
		expect(files[0].inThread).toBe(true);
		expect(files[1].inThread).toBe(false);
	});

	it('marks readingAsOwner only when the org owner views an unjoined conversation', () => {
		const unjoined: Conversation = {
			id: 'c-unjoined',
			kind: 'channel',
			name: 'ops',
			purpose: 'Operations',
			members: ['sam', 'kai'],
			is_member: false,
			created_at: NOW
		};
		const state = makeState([unjoined]);
		const baseCtx = chatContext(SNAPSHOT, { now: NOW });
		const ownerMeta = resolveConversationHeaderMeta({
			view: { type: 'conversation', id: 'c-unjoined' },
			searching: false,
			conversation: unjoined,
			chatState: state,
			ctx: { ...baseCtx, actor: 'owner' },
			snapshot: SNAPSHOT
		});
		expect(ownerMeta.readingAsOwner).toBe(true);

		const memberMeta = resolveConversationHeaderMeta({
			view: { type: 'conversation', id: 'c-unjoined' },
			searching: false,
			conversation: unjoined,
			chatState: state,
			ctx: { ...baseCtx, actor: 'avery' },
			snapshot: SNAPSHOT
		});
		expect(memberMeta.readingAsOwner).toBe(false);
	});
});
