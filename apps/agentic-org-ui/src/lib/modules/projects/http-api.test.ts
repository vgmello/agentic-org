import { describe, expect, it, vi } from 'vitest';
import type { OrgSnapshot } from '$lib/proto';
import { createHttpProjectsApi } from './http-api';
import { OUTCOME_UNKNOWN } from './outcome';

const INSTANCE = '0193a5c0-0000-7000-8000-000000000001';
const ORG = '0193a5c0-0000-7000-8000-000000000002';
const ROOT_TEAM = '0193a5c0-0000-7000-8000-000000000003';
const CONTRIB_TEAM = '0193a5c0-0000-7000-8000-000000000004';
const PROJ = '0193a5c0-0000-7000-8000-000000000005';
const NEW_TEAM = '0193a5c0-0000-7000-8000-000000000006';
const OP = '01a1c554-5200-7000-8000-000000000007';
const OP_2 = '01a1c554-5200-7000-8000-000000000008';

const SNAPSHOT: OrgSnapshot = {
	position: { epoch: 1, seq: 1 },
	teams: [
		{ id: ROOT_TEAM, name: 'Acme', slug: 'acme', version: 1 },
		{ id: CONTRIB_TEAM, name: 'Design', slug: 'design', owner_team_id: ROOT_TEAM, version: 1 }
	],
	members: []
};

describe('createHttpProjectsApi', () => {
	it.each([
		{ role: 'owner', team: undefined, archived: false, allowed: true, owner: true },
		{ role: 'ancestor', team: CONTRIB_TEAM, archived: false, allowed: true, owner: false },
		{ role: 'outsider', team: NEW_TEAM, archived: false, allowed: false, owner: false },
		{ role: 'pausedAgent', team: CONTRIB_TEAM, archived: false, allowed: false, owner: false },
		{ role: 'activeAgent', team: CONTRIB_TEAM, archived: false, allowed: true, owner: false },
		{ role: 'owner', team: undefined, archived: true, allowed: false, owner: true },
		{ role: 'missing', team: undefined, archived: false, allowed: false, owner: false }
	])(
		'projects file registration for $role when archived=$archived',
		async ({ role, team, archived, allowed, owner }) => {
			const employeeId = 'employee';
			const read = vi.fn().mockResolvedValue({
				status: 200,
				body: {
					result: {
						id: PROJ,
						number: 1,
						key: 'P-1',
						slug: 'checkout',
						name: 'Checkout',
						owner_team_id: ROOT_TEAM,
						contributing_team_ids: [],
						archived,
						revision: 1
					}
				}
			});
			const snapshot: OrgSnapshot = {
				...SNAPSHOT,
				teams: [...SNAPSHOT.teams, { id: NEW_TEAM, name: 'Other', slug: 'other', version: 1 }],
				members:
					role === 'missing'
						? []
						: [
								{
									id: employeeId,
									name: 'Employee',
									kind: role === 'pausedAgent' || role === 'activeAgent' ? 'agent' : 'person',
									...(role === 'pausedAgent' || role === 'activeAgent'
										? {
												agent: {
													role: 'developer',
													title: 'Developer',
													runtime: 'codex',
													messaging_name: 'test-agent',
													status: role === 'pausedAgent' ? 'paused' : 'active'
												}
											}
										: {}),
									home_team_id: team,
									owner,
									version: 1
								}
							]
			};
			const fileViewer = vi.fn(() => ({ employeeId, sessionGeneration: 4 }));
			const view = vi.fn().mockResolvedValue({ snapshot, sample: false });
			const queue = vi.fn();
			const api = createHttpProjectsApi({
				http: { read, submit: vi.fn() },
				orgApi: { view, command: vi.fn() },
				workItemsApi: { queue },
				instanceId: () => INSTANCE,
				fileViewer
			});
			const expected = allowed ? { employeeId, owner, sessionGeneration: 4 } : undefined;
			const { signal } = new AbortController();
			expect(await api.fileAccess(ORG, PROJ, signal)).toEqual({
				writer: expected,
				position: snapshot.position,
				archived,
				revision: 1
			});
			expect(fileViewer).toHaveBeenCalledExactlyOnceWith(ORG);
			expect(view.mock.calls).toEqual([
				[ORG, signal],
				[ORG, signal]
			]);
			expect(read).toHaveBeenCalledExactlyOnceWith(
				`/api/v1/organizations/${ORG}/projects/${PROJ}`,
				signal
			);
			expect(view.mock.invocationCallOrder[0]).toBeLessThan(read.mock.invocationCallOrder[0]);
			expect(read.mock.invocationCallOrder[0]).toBeLessThan(view.mock.invocationCallOrder[1]);
			expect(queue).not.toHaveBeenCalled();
			expect((await api.project(ORG, PROJ)).viewer.files).toEqual(expected);
		}
	);

	it('refuses file access when membership changes while a project read is in flight', async () => {
		const employee = {
			id: 'employee',
			name: 'Employee',
			kind: 'person' as const,
			home_team_id: CONTRIB_TEAM,
			version: 1
		};
		const view = vi
			.fn()
			.mockResolvedValueOnce({ snapshot: { ...SNAPSHOT, members: [employee] }, sample: false })
			.mockResolvedValueOnce({
				snapshot: {
					...SNAPSHOT,
					position: { epoch: 1, seq: 2 },
					members: [{ ...employee, home_team_id: NEW_TEAM, version: 2 }]
				},
				sample: false
			});
		const read = vi.fn().mockResolvedValue({
			status: 200,
			body: {
				result: {
					id: PROJ,
					number: 1,
					key: 'P-1',
					slug: 'checkout',
					name: 'Checkout',
					owner_team_id: ROOT_TEAM,
					contributing_team_ids: [],
					archived: false,
					revision: 1
				}
			}
		});
		const api = createHttpProjectsApi({
			http: { read, submit: vi.fn() },
			orgApi: { view, command: vi.fn() },
			workItemsApi: { queue: vi.fn() },
			instanceId: () => INSTANCE,
			fileViewer: () => ({ employeeId: employee.id, sessionGeneration: 4 })
		});
		await expect(api.fileAccess(ORG, PROJ, new AbortController().signal)).rejects.toMatchObject({
			source: 'api',
			code: 'unavailable'
		});
	});

	it('creates a project with UUIDv7 operation_id (even from ULID draft id) and reads back HQ number', async () => {
		const submit = vi.fn().mockResolvedValue({
			status: 200,
			body: {
				outcome: 'completed',
				operation_id: OP,
				result: { id: PROJ, owner_team_id: NEW_TEAM }
			}
		});
		const read = vi.fn().mockResolvedValue({
			status: 200,
			body: {
				result: {
					id: PROJ,
					number: 1,
					key: 'P-1',
					slug: 'checkout',
					name: 'Checkout',
					owner_team_id: NEW_TEAM,
					contributing_team_ids: [],
					archived: false,
					revision: 1
				}
			}
		});
		const api = createHttpProjectsApi({
			http: { read, submit },
			orgApi: {
				view: vi.fn().mockResolvedValue({ snapshot: SNAPSHOT, sample: false }),
				command: vi.fn()
			},
			instanceId: () => INSTANCE
		});

		const created = await api.create(ORG, {
			operationId: OP,
			name: 'Checkout',
			slug: 'checkout',
			owner: { kind: 'new', parentTeamId: ROOT_TEAM },
			developmentProcessId: null
		});
		expect(created).toEqual({ projectId: PROJ, number: 1 });
		expect(read).toHaveBeenCalledWith(`/api/v1/organizations/${ORG}/projects/${PROJ}`);
		expect(submit).toHaveBeenCalledWith(`/api/v1/organizations/${ORG}/projects`, {
			operation_id: OP,
			scope: { kind: 'organization', instance_id: INSTANCE, org_id: ORG },
			params: { name: 'Checkout', slug: 'checkout', parent_team_id: ROOT_TEAM }
		});
	});

	it('refuses a draft whose operation ID is not a UUIDv7 before sending', async () => {
		const submit = vi.fn();
		const api = createHttpProjectsApi({
			http: { read: vi.fn(), submit },
			orgApi: { view: vi.fn(), command: vi.fn() },
			instanceId: () => INSTANCE
		});
		await expect(
			api.create(ORG, {
				operationId: '01ARZ3NDEKTSV4RRFFQ69G5FAV',
				name: 'Checkout',
				slug: 'checkout',
				owner: { kind: 'existing', teamId: ROOT_TEAM },
				developmentProcessId: null
			})
		).rejects.toThrow();
		expect(submit).not.toHaveBeenCalled();
	});

	it('updates contributing teams via project.add_team and project.remove_team and refuses owner change honestly', async () => {
		let revision = 2;
		const read = vi.fn().mockImplementation(async () => ({
			status: 200,
			body: {
				result: {
					id: PROJ,
					number: 1,
					key: 'P-1',
					slug: 'checkout',
					name: 'Checkout',
					owner_team_id: ROOT_TEAM,
					contributing_team_ids: [CONTRIB_TEAM],
					archived: false,
					revision
				}
			}
		}));
		const command = vi.fn().mockImplementation(async () => {
			revision++;
			return { status: 'committed' };
		});
		const api = createHttpProjectsApi({
			http: { read, submit: vi.fn() },
			orgApi: { view: vi.fn().mockResolvedValue({ snapshot: SNAPSHOT, sample: false }), command },
			instanceId: () => INSTANCE,
			newEntityId: () => NEW_TEAM
		});

		await expect(
			api.setTeams(ORG, PROJ, {
				ownerTeamId: CONTRIB_TEAM,
				contributorTeamIds: [],
				expectedRevision: 2
			})
		).rejects.toMatchObject({ code: 'unsupported' });

		await api.setTeams(ORG, PROJ, {
			ownerTeamId: ROOT_TEAM,
			contributorTeamIds: [],
			expectedRevision: 2
		});
		expect(command).toHaveBeenCalledWith(ORG, {
			method: 'project.remove_team',
			params: { project_team_id: `${PROJ}:${CONTRIB_TEAM}`, expected_version: 2 }
		});
	});

	it('refuses a completed create without an ID, then Check status still finds the project', async () => {
		const submit = vi.fn().mockResolvedValue({
			status: 200,
			body: { outcome: 'completed', operation_id: OP, result: {} }
		});
		const read = vi
			.fn()
			.mockResolvedValueOnce({
				status: 200,
				body: {
					result: { kind: 'org', operation_id: OP, outcome: 'completed', result: { id: PROJ } }
				}
			})
			.mockResolvedValueOnce({
				status: 200,
				body: {
					result: {
						id: PROJ,
						number: 2,
						key: 'P-2',
						slug: 'ops',
						name: 'Ops',
						owner_team_id: NEW_TEAM,
						contributing_team_ids: [],
						archived: false,
						revision: 1
					}
				}
			});
		const api = createHttpProjectsApi({
			http: { read, submit },
			orgApi: {
				view: vi.fn().mockResolvedValue({ snapshot: SNAPSHOT, sample: false }),
				command: vi.fn()
			},
			instanceId: () => INSTANCE
		});

		const draft = {
			operationId: OP,
			name: 'Ops',
			slug: 'ops',
			owner: { kind: 'new' as const, parentTeamId: ROOT_TEAM },
			developmentProcessId: null
		};
		await expect(api.create(ORG, draft)).rejects.toMatchObject({
			message: "The change was made but its new ID wasn't returned. Refresh to see it."
		});
		expect(read).not.toHaveBeenCalled();
		expect(await api.createOperation(ORG, OP)).toEqual({
			state: 'applied',
			projectId: PROJ,
			number: 2
		});
		expect(read).toHaveBeenLastCalledWith(`/api/v1/organizations/${ORG}/projects/${PROJ}`);
	});

	it('resolves createOperation via OperationLookup outcome (accepted, completed, rejected) and reuses operation_id on retry', async () => {
		const submit = vi
			.fn()
			.mockResolvedValueOnce({ status: 504, body: { outcome: 'unknown' } })
			.mockResolvedValueOnce({ status: 504, body: { outcome: 'unknown' } })
			.mockResolvedValueOnce({ status: 504, body: { outcome: 'unknown' } });
		const read = vi
			.fn()
			.mockResolvedValueOnce({
				status: 200,
				body: { result: { kind: 'org', operation_id: OP, outcome: 'accepted' } }
			})
			.mockResolvedValueOnce({
				status: 200,
				body: {
					result: { kind: 'org', operation_id: OP, outcome: 'completed', result: { id: PROJ } }
				}
			})
			.mockResolvedValueOnce({
				status: 200,
				body: {
					result: {
						id: PROJ,
						number: 4,
						key: 'P-4',
						slug: 'billing',
						name: 'Billing',
						owner_team_id: NEW_TEAM,
						contributing_team_ids: [],
						archived: false,
						revision: 1
					}
				}
			})
			.mockResolvedValueOnce({
				status: 200,
				body: {
					result: {
						kind: 'org',
						operation_id: OP_2,
						outcome: 'rejected',
						error: { code: 'already_exists', message: 'Slug already taken.' }
					}
				}
			});
		const api = createHttpProjectsApi({
			http: { read, submit },
			orgApi: {
				view: vi.fn().mockResolvedValue({ snapshot: SNAPSHOT, sample: false }),
				command: vi.fn()
			},
			instanceId: () => INSTANCE
		});

		const draft = {
			operationId: OP,
			name: 'Billing',
			slug: 'billing',
			owner: { kind: 'new' as const, parentTeamId: ROOT_TEAM },
			developmentProcessId: null
		};
		await expect(api.create(ORG, draft)).rejects.toMatchObject({ code: OUTCOME_UNKNOWN });
		// Retry under the same draft operationId reuses operation_id and params.
		await expect(api.create(ORG, draft)).rejects.toMatchObject({ code: OUTCOME_UNKNOWN });
		expect(submit.mock.calls[0]).toEqual(submit.mock.calls[1]);

		expect(await api.createOperation(ORG, OP)).toEqual({ state: 'pending' });
		expect(await api.createOperation(ORG, OP)).toEqual({
			state: 'applied',
			projectId: PROJ,
			number: 4
		});

		await expect(
			api.create(ORG, {
				operationId: OP_2,
				name: 'Billing Two',
				slug: 'billing',
				owner: { kind: 'existing', teamId: ROOT_TEAM },
				developmentProcessId: null
			})
		).rejects.toMatchObject({ code: OUTCOME_UNKNOWN });
		expect(await api.createOperation(ORG, OP_2)).toEqual({
			state: 'not_applied',
			reason: 'Slug already taken.'
		});
	});
});
