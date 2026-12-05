import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import wire from '../../../../crates/org-proto/test-vectors/office-wire-shapes.json';
import { API_ERROR_CODES } from '$lib/proto';
import type {
	AgentProfile,
	CommandAccepted,
	Member,
	OfficeInfo,
	Organization,
	OrgSnapshot,
	Position,
	ProjectSummary,
	ProjectTeam,
	Team
} from '$lib/proto';

// Require every mirror key (including optional ones) so a TS-side rename also breaks this gate.
const exact =
	<T>() =>
	<const K extends readonly (keyof T)[]>(
		keys: K & (Exclude<keyof T, K[number]> extends never ? unknown : never)
	) =>
		keys;
const keys = {
	accepted: exact<CommandAccepted>()(['status', 'position', 'id', 'owner_team_id']),
	office: exact<OfficeInfo>()([
		'id',
		'organization_id',
		'name',
		'role',
		'host',
		'endpoint',
		'status',
		'status_reason',
		'next_restart_at'
	]),
	organization: exact<Organization>()(['id', 'name', 'created_at', 'offices']),
	snapshot: exact<OrgSnapshot>()([
		'position',
		'teams',
		'members',
		'projects',
		'project_teams',
		'areas'
	]),
	member: exact<Member>()([
		'id',
		'kind',
		'name',
		'handle',
		'home_team_id',
		'role_id',
		'title_in_team',
		'contact',
		'owner',
		'office_id',
		'reports_to_member_id',
		'agent',
		'builtin_key',
		'session_mode',
		'external_session',
		'created_at',
		'version'
	]),
	profile: exact<AgentProfile>()([
		'role',
		'title',
		'focus',
		'runtime',
		'model',
		'run_mode',
		'home',
		'messaging_name',
		'status',
		'offboarded_at'
	]),
	team: exact<Team>()(['id', 'name', 'slug', 'owner_team_id', 'lead_member_id', 'version']),
	project: exact<ProjectSummary>()([
		'id',
		'key',
		'name',
		'description',
		'repo',
		'integration_branch',
		'archived',
		'created_at',
		'version'
	]),
	projectTeam: exact<ProjectTeam>()(['id', 'project_id', 'team_id', 'version']),
	position: exact<Position>()(['epoch', 'seq'])
};
function expectKeys<K extends string>(
	value: object | undefined,
	all: readonly K[],
	omitted: readonly K[] = []
) {
	expect(value).toBeDefined();
	expect(Object.keys(value ?? {}).sort()).toEqual(
		all.filter((key) => !omitted.includes(key)).sort()
	);
}

// No Tauri wrapper or app-local fixture: this side of the serialization gate survives F1-03.
describe('canonical office wire payloads shared with Rust', () => {
	it('keeps API errors and command outcomes independent of desktop wrappers', () => {
		expect(Object.keys(wire.api_error).sort()).toEqual(['code', 'message']);
		expect(API_ERROR_CODES).toContain(wire.api_error.code);
		expectKeys(wire.command_accepted, keys.accepted, ['id', 'owner_team_id']);
		expect(wire.command_accepted.status).toBe('committed');
		expect(wire.command_accepted.position).toEqual({ epoch: 1, seq: 2 });
	});

	it('mirrors every org_proto::ErrorCode variant, in order', () => {
		const rust = readFileSync(
			new URL('../../../../crates/org-proto/src/error.rs', import.meta.url),
			'utf8'
		);
		const body = /pub enum ErrorCode \{([\s\S]*?)\n\}/.exec(rust)?.[1] ?? '';
		const variants = [...body.matchAll(/^\s*([A-Z]\w*),/gm)].map(([, name]) =>
			name.replace(/(?<!^)[A-Z]/g, (c) => `_${c}`).toLowerCase()
		);
		expect(API_ERROR_CODES).toEqual(variants);
	});

	it('keeps office and organization payloads without a desktop connection pair', () => {
		expectKeys(wire.office, keys.office, ['endpoint', 'status_reason', 'next_restart_at']);
		expectKeys(wire.organization, keys.organization);
		expect(wire.organization.offices).toEqual([wire.office]);
	});

	it('keeps the snapshot, placement and profile contract without the sample flag', () => {
		expectKeys(wire.snapshot, keys.snapshot, ['areas']);
		expect(wire.snapshot).not.toHaveProperty('memberships');
		const agent = wire.snapshot.members.find((member) => member.kind === 'agent');
		expectKeys(agent, keys.member, [
			'role_id',
			'contact',
			'owner',
			'builtin_key',
			'session_mode',
			'external_session',
			'created_at'
		]);
		expectKeys(agent?.agent, keys.profile, ['focus', 'model', 'home', 'offboarded_at']);
		expectKeys(wire.snapshot.teams[0], keys.team, ['owner_team_id']);
		expectKeys(wire.snapshot.projects[0], keys.project, [
			'description',
			'repo',
			'integration_branch',
			'archived',
			'created_at'
		]);
		expectKeys(wire.snapshot.project_teams[0], keys.projectTeam);
		expectKeys(wire.snapshot.position, keys.position);
		expect(agent).toMatchObject({
			handle: 'sam',
			home_team_id: 'eng',
			title_in_team: 'Staff engineer',
			office_id: 'office-1',
			reports_to_member_id: 'you'
		});
		expect(agent?.agent).toMatchObject({
			runtime: 'claude_code',
			status: 'active',
			run_mode: 'on_call'
		});
		expect(wire.snapshot.members.find((member) => member.owner)).not.toHaveProperty('office_id');
	});
});
