// Mock for src/lib/modules/settings/api.ts under `bun run dev:mock`. People, agents and projects come from the org mock so
// the ids match the other pages; who has an account comes from the members mock (signInOf), so General, Members and
// Settings › Members and access agree; everything else is JSON. Mutations change the answers in memory.
// Scenarios (query string): ?recovery=preparing|waiting|shown|shown_again|collected|collected_again|failed|unknown,
// ?admin=other (the viewer is the owner but not the administrator), ?settings=fails|slow|empty,
// ?localDomain=uninstalled|ready|enabled|pending|error|non_admin.
import { officeApi } from '$lib/modules/offices/office-api';
import { orgApi } from '$lib/modules/organization/api';
import type { SettingsApi } from '../../../src/lib/modules/settings/api';
import type {
	GeneralSettings,
	LocalDomainView,
	RecoveryState
} from '../../../src/lib/modules/settings/types';
import general from '../data/settings/general.json' with { type: 'json' };
import { signInOf } from './members';

const query = () => new URLSearchParams(location.search);
const wait = () =>
	query().get('settings') === 'slow'
		? new Promise<void>((r) => setTimeout(r, 2500))
		: Promise.resolve();
async function gate() {
	await wait();
	if (query().get('settings') === 'fails')
		throw {
			source: 'app',
			code: 'unreachable',
			message: "HQ didn't answer. Check that it's running, then try again."
		};
}

let administrator = { memberId: 'you', username: general.administrator.username };
/** Usernames of accounts tied to people here; whether the account still exists is `signInOf` (the members mock). */
const accounts: Record<string, string> = {
	...general.accounts,
	you: general.administrator.username
};

/** The instance's administrator account (handed over in General); Settings › Members and access reads it too. */
export const administratorAccount = () => ({ ...administrator });
/** The username of a person's account, when they have one. */
export const usernameOf = (memberId: string): string | undefined =>
	signInOf(memberId).account ? accounts[memberId] : undefined;

async function snapshot(organizationId: string) {
	return (await orgApi.view(organizationId)).snapshot;
}

async function general_(organizationId: string): Promise<GeneralSettings> {
	const { members } = await snapshot(organizationId);
	const org = (await officeApi.connections()).find(
		(c) => c.organization.id === organizationId
	)?.organization;
	const other = query().get('admin') === 'other';
	const admin = other ? { memberId: 'avery', username: 'avery' } : administrator;
	const isAdministrator = admin.memberId === 'you';
	const person = members.find((m) => m.id === admin.memberId);
	const recovery = (general.recoveries as Record<string, RecoveryState>)[
		query().get('recovery') ?? 'waiting'
	] ?? { state: 'waiting' };
	return {
		organization: { id: organizationId, name: org?.name ?? 'Organization' },
		workspace: general.workspace.replace('Lumen Labs', org?.name ?? 'Organization'),
		hqMachine: general.hqMachine,
		instance: general.instance,
		runtimes: general.runtimes as GeneralSettings['runtimes'],
		viewer: { isOwner: true, isAdministrator },
		recovery,
		administrator: {
			username: admin.username,
			...(person ? { person: person.name } : {}),
			isYou: isAdministrator
		},
		handOverCandidates: members
			.filter((m) => m.kind === 'person' && usernameOf(m.id) && m.id !== administrator.memberId)
			.map((m) => ({ memberId: m.id, name: m.name, username: accounts[m.id] }))
	};
}

let localDomainOverride: LocalDomainView | undefined;
let localDomainScenarioKey: string | undefined;
let pendingPollCount = 0;

function baseLocalDomainView(scenario: string): LocalDomainView {
	const base: LocalDomainView = {
		enabled: false,
		domain: 'app.agentic-org.internal',
		origin: 'https://app.agentic-org.internal',
		active_origin: 'http://127.0.0.1:4190',
		switcher_url: 'https://agentic-org.internal/__hqs',
		loopback_ip: '127.0.0.2',
		dns_port: 15353,
		ca_fingerprint: 'a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90',
		leaf_fingerprint: '9f8e7d6c5b4a39281706f5e4d3c2b1a09f8e7d6c5b4a39281706f5e4d3c2b1a0',
		os_dns_configured: true,
		os_socket_activation_installed: true,
		os_socket_activation_active: true,
		os_ca_trusted: true,
		router_running: true,
		route_registered: false,
		headless_fallback_command: 'agentic-org domain enable',
		pending: false,
		issues: []
	};

	switch (scenario) {
		case 'uninstalled':
			return {
				...base,
				os_dns_configured: false,
				os_socket_activation_installed: false,
				os_socket_activation_active: false,
				os_ca_trusted: false,
				router_running: false,
				issues: ['Shared machine local ingress router is not installed yet.']
			};
		case 'enabled':
		case 'disable_error':
			return {
				...base,
				enabled: true,
				active_origin: base.origin,
				redirect_legacy_port: 4190,
				route_registered: true
			};
		case 'pending':
			return {
				...base,
				pending: true
			};
		default:
			return base;
	}
}

function currentLocalDomainScenario(): string {
	return query().get('localDomain') ?? 'ready';
}

function resolveMockLocalDomain(): LocalDomainView {
	const scenario = currentLocalDomainScenario();
	if (scenario !== localDomainScenarioKey) {
		localDomainScenarioKey = scenario;
		localDomainOverride = undefined;
		pendingPollCount = 0;
	}
	if (localDomainOverride)
		return { ...localDomainOverride, issues: [...localDomainOverride.issues] };
	const view = baseLocalDomainView(scenario);
	if (scenario === 'pending') {
		pendingPollCount++;
		if (pendingPollCount >= 2) {
			localDomainOverride = baseLocalDomainView('enabled');
			return { ...localDomainOverride, issues: [...localDomainOverride.issues] };
		}
	}
	return view;
}

export const settingsApi: SettingsApi = {
	async general(organizationId) {
		await gate();
		return general_(organizationId);
	},
	async handOverAdministrator(organizationId, memberId, password) {
		await wait();
		if (password === 'wrong')
			throw {
				source: 'app',
				code: 'wrong_password',
				message: "That password doesn't match. Try again."
			};
		if (!usernameOf(memberId))
			throw {
				source: 'app',
				code: 'not_found',
				message: "That person doesn't have an account any more."
			};
		administrator = { memberId, username: accounts[memberId]! };
		return general_(organizationId);
	},
	async localDomainStatus() {
		await wait();
		const scenario = currentLocalDomainScenario();
		if (scenario === 'non_admin') {
			throw {
				source: 'api',
				code: 'not_authorized',
				message: 'Only the instance administrator can configure HTTPS.'
			};
		}
		if (scenario === 'error' || query().get('settings') === 'fails') {
			throw {
				source: 'api',
				code: 'unavailable',
				message: 'Local domain status could not be loaded.'
			};
		}
		return resolveMockLocalDomain();
	},
	async localDomainEnable() {
		await wait();
		const scenario = currentLocalDomainScenario();
		if (scenario === 'non_admin') {
			throw {
				source: 'api',
				code: 'not_authorized',
				message: 'Only the instance administrator can configure HTTPS.'
			};
		}
		const current = resolveMockLocalDomain();
		if (!current.router_running) {
			throw {
				source: 'api',
				code: 'conflict',
				message: 'Local domain could not be updated in the current state.'
			};
		}
		localDomainOverride = {
			...current,
			enabled: true,
			active_origin: current.origin,
			redirect_legacy_port: 4190,
			route_registered: true,
			pending: false,
			last_error: undefined,
			issues: []
		};
		return { ...localDomainOverride, issues: [] };
	},
	async localDomainDisable() {
		await wait();
		const scenario = currentLocalDomainScenario();
		if (scenario === 'non_admin') {
			throw {
				source: 'api',
				code: 'not_authorized',
				message: 'Only the instance administrator can configure HTTPS.'
			};
		}
		if (scenario === 'disable_error') {
			throw {
				source: 'api',
				code: 'conflict',
				message: 'Local domain could not be updated in the current state.'
			};
		}
		const current = resolveMockLocalDomain();
		localDomainOverride = {
			...current,
			enabled: false,
			active_origin: 'http://127.0.0.1:4190',
			redirect_legacy_port: undefined,
			route_registered: false,
			pending: false,
			last_error: undefined,
			issues: []
		};
		return { ...localDomainOverride, issues: [] };
	}
};
