import { describe, expect, it, vi } from 'vitest';
import type { OrgSnapshot } from '$lib/proto';
import { createAgentLifecycle } from './agent-lifecycle';

const agent = (id: string, extra: Record<string, unknown> = {}) => ({
	id,
	kind: 'agent' as const,
	name: id,
	handle: id,
	home_team_id: 't-eng',
	version: 7,
	agent: {
		role: 'engineer',
		title: 'Engineer',
		runtime: 'claude_code' as const,
		messaging_name: id,
		status: 'active' as const
	},
	...extra
});

const snapshot: OrgSnapshot = {
	position: { epoch: 1, seq: 3 },
	teams: [{ id: 't-eng', name: 'Engineering', slug: 'engineering', version: 1 }],
	members: [
		{ id: 'm-owner', kind: 'person', name: 'Vinicius', owner: true, version: 1 },
		agent('m-noor'),
		agent('m-hr', { builtin_key: 'hr' })
	],
	projects: [],
	project_teams: []
};

const ORG = 'org-1';
const ok = { status: 200, body: { result: { id: 'm-noor', version: 8 } } };

function setup(reply: { status: number; body: unknown } = ok) {
	const submit = vi.fn<(path: string, body: unknown) => Promise<typeof reply>>(async () => reply);
	const api = createAgentLifecycle({
		http: { submit },
		orgApi: { view: async () => ({ snapshot, sample: false }) }
	});
	return { api, submit };
}

const sent = (submit: ReturnType<typeof setup>['submit'], call = 0) =>
	submit.mock.calls[call] as [string, Record<string, unknown>];

describe('pausing and resuming an agent', () => {
	it('posts agents/set-status with a command_id, the version the caller saw and paused', async () => {
		const { api, submit } = setup();
		await api.setPaused(ORG, 'm-noor', true, 5);
		const [path, body] = sent(submit);
		expect(path).toBe('/api/v1/organizations/org-1/agents/set-status');
		expect(body).toEqual({
			command_id: expect.stringMatching(/^[0-9a-f-]{36}$/),
			member_id: 'm-noor',
			expected_version: 5,
			paused: true
		});
	});

	it("resumes with paused false, on the agent's current version when none was seen", async () => {
		const { api, submit } = setup();
		await api.setPaused(ORG, 'm-noor', false);
		expect(sent(submit)[1]).toMatchObject({ expected_version: 7, paused: false });
	});

	it('gives each call its own command_id', async () => {
		const { api, submit } = setup();
		await api.setPaused(ORG, 'm-noor', true);
		await api.setPaused(ORG, 'm-noor', true);
		expect(sent(submit, 0)[1].command_id).not.toBe(sent(submit, 1)[1].command_id);
	});

	it('refuses a built-in agent without calling the office', async () => {
		const { api, submit } = setup();
		await expect(api.setPaused(ORG, 'm-hr', true)).rejects.toMatchObject({
			code: 'not_authorized'
		});
		expect(submit).not.toHaveBeenCalled();
	});
});

describe('offboarding an agent', () => {
	it('posts agents/offboard with a command_id and the version', async () => {
		const { api, submit } = setup();
		await api.offboard(ORG, 'm-noor', 6);
		const [path, body] = sent(submit);
		expect(path).toBe('/api/v1/organizations/org-1/agents/offboard');
		expect(body).toEqual({
			command_id: expect.stringMatching(/^[0-9a-f-]{36}$/),
			member_id: 'm-noor',
			expected_version: 6
		});
	});

	it('refuses a built-in agent, and one that has left, without calling the office', async () => {
		const { api, submit } = setup();
		await expect(api.offboard(ORG, 'm-hr')).rejects.toMatchObject({ code: 'not_authorized' });
		await expect(api.offboard(ORG, 'ghost')).rejects.toMatchObject({ code: 'not_found' });
		expect(submit).not.toHaveBeenCalled();
	});
});

describe('editing an agent', () => {
	it('posts agents/update with only what changed: the role is role_text', async () => {
		const { api, submit } = setup();
		await api.update(
			ORG,
			'm-noor',
			{ name: ' Noor B ', role: 'staff engineer', title: 'Staff', focus: 'the office' },
			4
		);
		const [path, body] = sent(submit);
		expect(path).toBe('/api/v1/organizations/org-1/agents/update');
		expect(body).toEqual({
			command_id: expect.stringMatching(/^[0-9a-f-]{36}$/),
			member_id: 'm-noor',
			expected_version: 4,
			name: 'Noor B',
			role_text: 'staff engineer',
			title: 'Staff',
			focus: 'the office'
		});
	});

	it('clears the focus when it is emptied, and sends nothing else', async () => {
		const { api, submit } = setup();
		await api.update(ORG, 'm-noor', { focus: '  ' });
		expect(sent(submit)[1]).toEqual({
			command_id: expect.any(String),
			member_id: 'm-noor',
			expected_version: 7,
			clear_focus: true
		});
	});

	it("refuses a built-in agent's name and role, and allows its title", async () => {
		const { api, submit } = setup();
		await expect(api.update(ORG, 'm-hr', { name: 'Other' })).rejects.toMatchObject({
			code: 'not_authorized'
		});
		expect(submit).not.toHaveBeenCalled();
		await api.update(ORG, 'm-hr', { title: 'People lead' });
		expect(submit).toHaveBeenCalledTimes(1);
	});
});

describe('the office refusing', () => {
	const refusal = (status: number, code: string) => ({
		status,
		body: { error: { code, message: `refused: ${code}` } }
	});

	it.each([
		['not_authorized', 403],
		['conflict', 409]
	])('maps %s to the same code, with the office wording', async (code, status) => {
		const { api } = setup(refusal(status, code));
		for (const run of [
			() => api.setPaused(ORG, 'm-noor', true),
			() => api.offboard(ORG, 'm-noor'),
			() => api.update(ORG, 'm-noor', { title: 'Lead' })
		]) {
			await expect(run()).rejects.toMatchObject({
				source: 'api',
				code,
				message: `refused: ${code}`
			});
		}
	});

	it('says the change is unconfirmed when the call itself fails', async () => {
		const api = createAgentLifecycle({
			http: {
				submit: vi.fn(async () => {
					throw new Error('offline');
				})
			},
			orgApi: { view: async () => ({ snapshot, sample: false }) }
		});
		await expect(api.offboard(ORG, 'm-noor')).rejects.toMatchObject({ code: 'unavailable' });
	});
});
