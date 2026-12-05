// Hand-written mirror of the `org-proto` crate's types (crates/org-proto/src/{types,calls,error}.rs).
// Keep every wire type in this one file, so swapping in generated types touches nothing else.

/** An office's role in its organization. Missing or unrecognised means `unknown`, never HQ. */
export type OfficeRole = 'hq' | 'satellite' | 'unknown';

/** Missing or unrecognised means `unknown`, never healthy. */
export type OfficeStatus =
	'active' | 'starting' | 'pending' | 'offline' | 'unavailable' | 'update_needed' | 'unknown';

/** Why an office is not running (`org_proto::OfficeStatusReason`); a reason this build doesn't know reads as `unknown`. */
export type OfficeStatusReason =
	| 'in_use'
	| 'storage_error'
	| 'invalid_request'
	| 'unsupported_version'
	| 'crashed'
	| 'start_timeout'
	| 'restarts_exhausted'
	| 'stopped_by_owner'
	| 'unknown';

/** An office: a node of one organization, run by its own server process. */
export interface OfficeInfo {
	id: string;
	organization_id: string;
	name: string;
	role?: OfficeRole;
	/** Where it runs, for display: "This computer" or a machine name. */
	host: string;
	/** How to reach it from this machine, when it is on this machine. */
	endpoint?: string;
	status?: OfficeStatus;
	/** Why it is `offline` or `unavailable`, when the host knows (`office.status_changed` capability). */
	status_reason?: OfficeStatusReason;
	/** RFC 3339: when the host will start it again, while it is `offline` with a restart pending. */
	next_restart_at?: string;
}

/**
 * What the shell's live status feed sends (`office-status`): the whole list of this computer's offices (when the feed
 * starts and after it reconnects), or one office's updated record (`office.status_changed`).
 */
export type StatusUpdate =
	{ kind: 'offices'; offices: OfficeInfo[] } | { kind: 'office'; office: OfficeInfo };

/** Set when an office server answers `hello`. */
export interface OfficeHello {
	organization_name: string;
	office: OfficeInfo;
}

export interface HelloResult {
	api_version: number;
	server_version: string;
	/** The machine, for display: "This computer". */
	host: string;
	/** Absent when this machine's host answers. */
	office?: OfficeHello;
	/** Optional calls and events the server implements (`office.restart`, `office.status_changed`, ...). Absent means none; ignore names you don't know. */
	capabilities?: string[];
}

export interface Organization {
	id: string;
	name: string;
	/** RFC 3339, UTC, with milliseconds. Ids are opaque (ULIDs): never parse them. */
	created_at: string;
	/** Its offices; from this machine's host, its offices on this machine (HQ first). */
	offices: OfficeInfo[];
}

/**
 * An organization and its office on this machine (HQ first), which the app is connected to.
 * App-local: remembered between launches, not part of `org-proto`.
 */
export interface Connection {
	office: OfficeInfo;
	organization: Organization;
}

/** The last copy, shown read-only while HQ can't be reached (PRJ-4). */
export interface StaleCopy {
	/** RFC 3339. */
	copiedAt: string;
}

export interface OrganizationCreateParams {
	name: string;
}

export interface ListOrganizationsResult {
	organizations: Organization[];
}

/**
 * Errors the office reports (`org-proto`). Treat any code you don't recognise as `unknown`:
 * the server may grow new ones.
 */
export const API_ERROR_CODES = [
	'invalid_request',
	'unknown_method',
	'invalid_name',
	'already_exists',
	'storage_error',
	'cycle',
	'not_empty',
	'not_a_member',
	'owner_protected',
	'not_found',
	'conflict',
	'snapshot_required',
	'expired',
	'clock_skew',
	'unknown_recipient',
	'not_authorized',
	'unavailable',
	// The host is still starting (its startup discards are running): retry shortly.
	'not_ready',
	'timeout',
	// A write over the size limit; the connection is not bound to a member; required checklist
	// steps are not done.
	'too_large',
	'not_bound',
	'checklist_incomplete',
	// `hello` offered no version the server speaks; it closes the connection.
	'unsupported_version',
	'operation_reused',
	// A reserved organization create was cancelled or abandoned.
	'cancelled',
	'rate_limited',
	// The protocol has the call; this office does not serve it yet. Not temporary: unlike
	// `unavailable`, a retry against the same build answers the same.
	'unsupported',
	// A server-enforced mutation policy refused the write. Permanent: a retry answers the same.
	'policy_violation',
	'copilot_unavailable',
	'copilot_failed',
	'copilot_busy',
	'unknown'
] as const;
export type ApiErrorCode = (typeof API_ERROR_CODES)[number];

/** Errors from making the office ready. These belong to the app, not to `org-proto`. */
export type SetupErrorCode = 'unreachable';

/** What every failed call looks like to the UI. `source` says which layer failed. */
export type AppError =
	| { source: 'api'; code: ApiErrorCode; message: string }
	| { source: 'setup'; code: SetupErrorCode; message: string }
	| { source: 'app'; code: string; message: string };

/** Trimmed, no control, invisible or direction-changing characters (OrganizationName). The office is the authority; the app only pre-checks. */
export const ORGANIZATION_NAME_MAX_CHARS = 64;

// ---- The organization's structure (crates/org-proto/src/org.rs) -----------------------------

/** A position in the organization's event log: `(epoch, seq)`, compared in that order. */
export interface Position {
	epoch: number;
	seq: number;
}

/** The organization changed, and its log is now at `position`. */
export interface OrgChangedNotice {
	organization_id: string;
	position: Position;
}

/**
 * What the shell's live feed sends (`org-feed`): a change, or whether the feed is subscribed. While `live` is
 * false the screens are not being kept up to date.
 */
export type OrgFeedNotice =
	| ({ kind: 'changed' } & OrgChangedNotice)
	| { kind: 'resync'; organization_id: string }
	| { kind: 'live'; organization_id: string; live: boolean };

/** A team. Teams own teams (a tree). Optional lead: a member of the team. */
export interface Team {
	id: string;
	name: string;
	slug: string;
	owner_team_id?: string;
	lead_member_id?: string;
	version: number;
}

/** A kind this build doesn't know decodes as `unknown` (a missing kind is an error on the wire). */
export type MemberKind = 'agent' | 'person' | 'unknown';

/** How the office knows a member is driven (`org_proto::external_auth::MemberSessionMode`). */
export type MemberSessionMode = 'external' | 'office_managed' | 'local_human';

/** Lease health of an external (BYOA) member session (`org_proto::external_auth::LeaseState`). */
export type LeaseState = 'active' | 'expiring' | 'expired';

/** Public lease summary for an external (BYOA) member. Host and workspace paths are excluded. */
export interface ExternalSessionSummary {
	harness?: string;
	connected_office_id: string;
	connected_office_name: string;
	lease_state: LeaseState;
	lease_expires_at: string;
}

/** What an agent runs on. A runtime this build doesn't know is `unknown` (or `{ other }` for a named one). */
export type AgentRuntime = 'claude_code' | 'codex' | 'antigravity' | { other: string } | 'unknown';
/** Whether the agent takes work. `unknown` is never read as working. */
export type AgentStatus = 'active' | 'paused' | 'offboarded' | 'unknown';
/** How an agent is run. Missing means a person starts it. */
export type RunMode = 'always_on' | 'on_call' | 'unknown';

/** Who an agent is and how it runs (`AgentProfile` in org-proto). Set for agents, absent for people. */
export interface AgentProfile {
	role: string;
	title: string;
	focus?: string;
	runtime: AgentRuntime;
	model?: string;
	run_mode?: RunMode;
	/** An absolute path on the agent's office's machine, shown and never opened by the app. */
	home?: string;
	/** The handle agents address it by (`--to <handle>`). */
	messaging_name: string;
	status: AgentStatus;
	/** RFC 3339, set exactly when `status` is `offboarded`. */
	offboarded_at?: string;
}

/**
 * An agent or a person. The owner is a person with `owner: true`: in no team, full rights
 * everywhere. `office_id` places an agent in an office; people aren't placed in offices.
 * `reports_to_member_id` empty means directly to the owner; reporting lines are separate from teams.
 */
export interface Member {
	id: string;
	kind: MemberKind;
	name: string;
	handle?: string;
	home_team_id?: string;
	role_id?: string;
	title_in_team?: string;
	contact?: string;
	owner?: boolean;
	office_id?: string;
	reports_to_member_id?: string;
	/** Agents only. */
	agent?: AgentProfile;
	/** Built-in agent identifier ('hr' | 'chief_of_staff'), set by HQ when built-in. */
	builtin_key?: string;
	/** Absent when the answering office cannot establish the member's session mode. */
	session_mode?: MemberSessionMode;
	/** Public lease summary when `session_mode === 'external'`. */
	external_session?: ExternalSessionSummary;
	/** RFC 3339, set by HQ when the member was created; missing on older records. */
	created_at?: string;
	version: number;
}

export function isBuiltInHandle(
	kind: MemberKind | undefined,
	handle?: string | null,
	role?: string | null,
	builtinKey?: string | null
): boolean {
	if (kind !== 'agent') return false;
	if (typeof builtinKey === 'string' && builtinKey.length > 0) {
		return builtinKey === 'hr' || builtinKey === 'chief_of_staff';
	}
	const h = (handle ?? '').trim().toLowerCase().replace(/^@/, '');
	const r = (role ?? '').trim().toLowerCase();
	if (h === 'hr' || h === 'chief-of-staff' || h === 'tess-cos' || /^tess-cos-\d+$/.test(h)) {
		return true;
	}
	if (h === 'tess' && (r === '' || r.includes('chief of staff'))) return true;
	return false;
}

/**
 * True for built-in organization agents (HR and Chief of Staff / Tess) that cannot be renamed,
 * offboarded, or deleted while the organization exists (TASK-80.1, doc-78).
 */
export function isBuiltInAgent(member: Member | undefined): boolean {
	if (!member) return false;
	return isBuiltInHandle(
		member.kind,
		member.handle ?? member.agent?.messaging_name,
		member.agent?.role,
		member.builtin_key
	);
}

/** A team working on a project. Usually one per project; several teams can share one. */
export interface ProjectTeam {
	id: string;
	project_id: string;
	team_id: string;
	version: number;
}

/** What the charts need to show a project (`org_proto::Project`; only the fields the app reads so far). */
export interface ProjectSummary {
	id: string;
	/** The project's short key; empty on a record from before keys existed. */
	key?: string;
	name: string;
	description?: string;
	/** The repository HQ resolved from the spec it was given (`org_proto::ProjectRepo`); the app never sends one. */
	repo?: { host: string; default_branch: string; path?: string };
	integration_branch?: string;
	archived?: boolean;
	created_at?: string;
	/** 0 on a record from before projects had versions. */
	version?: number;
}

/** A part of a project, for routing bugs (`org_proto::Area`). */
export interface Area {
	id: string;
	project_id: string;
	name: string;
	team_id?: string;
	lead_member_id?: string;
	general?: boolean;
	deleted?: boolean;
	replaced_by?: string;
	version: number;
}

/**
 * An organization's structure as the app reads it. App-local (not in `org-proto`): `sample` is true while the
 * snapshot is invented because the office behind it is the mock.
 */
export interface OrgView {
	snapshot: OrgSnapshot;
	sample: boolean;
}

/** What happened to an organization command: committed by HQ, checked in dry-run, or queued while HQ is unreachable. */
export type CommandStatus = 'committed' | 'checked' | 'queued' | 'unknown';

/** The answer to every organization command (an error means HQ rejected it). */
export interface CommandAccepted {
	status: CommandStatus;
	/** Set when `status` is `committed`. */
	position?: Position;
	/** The office-minted ID of the entity a create made. */
	id?: string;
	/** The owning team a project create made for it. */
	owner_team_id?: string;
}

/** Everything the org chart needs, as of `position` (`org.snapshot`). */
export interface OrgSnapshot {
	position: Position;
	teams: Team[];
	members: Member[];
	projects?: ProjectSummary[];
	project_teams?: ProjectTeam[];
	/** Every project's areas, deleted ones (tombstones) included. */
	areas?: Area[];
}

/** Normalize anything thrown by a call into an `AppError`. */
export function toAppError(e: unknown): AppError {
	if (e && typeof e === 'object' && 'source' in e && 'code' in e && 'message' in e) {
		const error = e as AppError;
		// A newer office may send a code this build doesn't know: treat it as `unknown`.
		if (error.source === 'api' && !API_ERROR_CODES.includes(error.code as ApiErrorCode))
			// `message` is spelled out: on an Error it is not enumerable, so the spread alone would drop it.
			return { ...error, message: error.message, code: 'unknown' };
		return error;
	}
	return { source: 'app', code: 'internal', message: e instanceof Error ? e.message : String(e) };
}

export * from './proto-work';
export * from './proto-work-calls';
