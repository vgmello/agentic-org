// What the Organization settings screens read and change. Shapes follow docs/design/organization-data (accounts and
// recovery: server-installation-and-access-ux §4a). Prices and costs belong to the costs module.

/** The recovery code's state as HQ reports it (§4a.6). The code itself never reaches the browser (RCV-1). */
export type RecoveryState =
	| { state: 'preparing' }
	| { state: 'waiting' }
	| { state: 'shown'; shownOn?: string; again?: { count: number; lastOn?: string } }
	| {
			state: 'collected';
			collectedOn?: string;
			shownOn?: string;
			again?: { count: number; lastOn?: string };
	  }
	| { state: 'failed'; reason: string }
	| { state: 'unknown' };

export type RuntimeId = 'claude_code' | 'codex' | 'antigravity';

/** One supported runtime on this organization's offices. No credential, path or token is part of it. */
export interface RuntimeSupport {
	id: RuntimeId;
	label: string;
	availability: 'ready' | 'needs_setup' | 'unknown';
	/** Where it was seen, or what is missing: "Ready on Main office". */
	note: string;
}

export interface HandOverCandidate {
	memberId: string;
	name: string;
	username: string;
}

export interface GeneralSettings {
	organization: { id: string; name: string };
	/** The organization's workspace on the HQ machine (read-only). */
	workspace: string;
	/** The name HQ reports for its machine. */
	hqMachine: string;
	/** The instance's name; `default` when it has none. */
	instance: string;
	runtimes: RuntimeSupport[];
	viewer: { isOwner: boolean; isAdministrator: boolean };
	recovery: RecoveryState;
	administrator: { username: string; person?: string; isYou: boolean };
	/** Accounts tied to a person in one of the administrator's organizations: who the role can be handed to. */
	handOverCandidates: HandOverCandidate[];
}

/**
 * Current local-domain ingress state returned by `/api/v1/instance/local-domain`
 * (`GET`, `/enable`, `/disable`). Never carries private keys, session handles, or secrets.
 */
export interface LocalDomainView {
	enabled: boolean;
	domain: string;
	origin: string;
	active_origin: string;
	switcher_url: string;
	loopback_ip?: string;
	dns_port?: number;
	redirect_legacy_port?: number;
	ca_fingerprint?: string;
	leaf_fingerprint?: string;
	os_dns_configured: boolean;
	os_socket_activation_installed: boolean;
	os_socket_activation_active: boolean;
	os_ca_trusted: boolean;
	router_running: boolean;
	route_registered: boolean;
	headless_fallback_command?: string;
	pending: boolean;
	last_error?: string;
	issues: string[];
}
