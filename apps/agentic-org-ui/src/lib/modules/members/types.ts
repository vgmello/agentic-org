// What the Members directory, the member profile and its tabs read. Field names follow the employee contract
// (docs/design/organization-data/04-agent-structure.md) where the record exists; presence, readiness and turns
// are observations the office reports (our-org-in-the-app §5, employee-supervision-ux §1, agent-run-modes-ux §1).

import type { AgentBlocker } from '$lib/platform/workspace/agent-blocker';
import type { ExternalSessionSummary, PresenceId } from '$lib/platform/workspace/presence';

/** A team as rows and headers name it: its name and its readable reference (TEAM-3). */
export interface TeamRef {
	id: string;
	name: string;
	/** `TEAM-<number>`; empty while HQ has not numbered it. */
	ref: string;
}

export interface MemberRef {
	id: string;
	name: string;
}

/** The one presence vocabulary (our-org-in-the-app §5); unknown is never guessed: rows omit it. */
export type { PresenceId };

export interface Presence {
	id: PresenceId;
	/** Who it waits on and for how long: "from Ana · 12 min". */
	detail?: string;
}

export type { AgentBlocker };

/** Employment status (`status` in profile.md), separate from observed presence (§7.0). */
export type EmployeeStatus = 'active' | 'paused' | 'inactive';

/** Where an agent runs: the office and when the office last reported it. `null` for an agent: Unplaced. */
export interface Placement {
	id: string;
	name: string;
	/** RFC 3339: the office's last observation. */
	observedAt?: string;
}

/** One row of the Members directory: a person or an agent. */
export interface MemberRow {
	id: string;
	kind: 'agent' | 'person';
	name: string;
	/** Stored without `@`. */
	handle: string;
	/** Role or title, as recorded (role_text when no role is referenced). */
	role?: string;
	status: EmployeeStatus;
	/** The organization's owner: a person, shown once with an Owner badge (§7.2). */
	owner: boolean;
	/** Built-in agent identifier ('hr' | 'chief_of_staff'), set by HQ when built-in. */
	builtinKey?: string;
	/** A person with an account (§7.4). Never true for an agent. */
	canSignIn: boolean;
	/** Omitted while unknown. People have one only while actually online. */
	presence?: Presence;
	/** Required on a valid record; missing means an invalid record, shown as a problem. */
	homeTeam?: TeamRef;
	/** Agents only: `null` is Unplaced. Always `undefined` for a person (PEOPLE-6). */
	office?: Placement | null;
	/** Explicit `reports_to_employee_id`; undefined is No explicit manager. */
	reportsTo?: MemberRef;
	/** Agents: the key of the task its live turn serves (office presence `current_task_id`); absent when none. */
	currentTaskKey?: string;
	/** Public lease summary when the member has an active typed `external` session; absent otherwise. */
	externalSession?: ExternalSessionSummary;
	/** Agents: the runtime and model it runs on, in words ("Claude Code · claude-sonnet-5"). */
	runsOn?: string;
	/** Agents: how it is started, in words. */
	howItRuns?: string;
	contact?: string;
	directReports: number;
	/** RFC 3339, for Former members: when the record became inactive, if HQ recorded it. */
	inactiveSince?: string;
}

export type TurnState =
	| 'accepted'
	| 'running'
	| 'switching'
	| 'blocked'
	| 'recovery_required'
	| 'succeeded'
	| 'failed'
	| 'cancelled'
	| 'ended';

/** The execution view (employee-supervision-ux §1): what was asked for, what actually ran and where. */
export interface ExecutionView {
	/** From execution.md; null when the agent has no execution configuration. */
	requested: { pool: string; model: string } | null;
	/** The connection of the current or last actual attempt. */
	connection?: string;
	/** The logical turn's state, or `idle` with no open turn. */
	turnState: TurnState | 'idle';
	office?: { name: string; generation: number; observedAt?: string };
	/** Concrete reasons it can't start (missing binding, sign-in, stale entitlement, coordinator outage…). */
	readiness: { known: boolean; reasons: string[] };
	/** The managed home, read-only, from the owning office. */
	home?: string;
}

/** The Supervision line: words and times, never colour alone. */
export interface Supervision {
	health: string;
	tone: 'ok' | 'waiting' | 'problem' | 'unknown';
	/** Every unresolved manual, security or budget reason. */
	holds: string[];
	/** A Pause accepted at HQ that the office has not confirmed yet. */
	stopPending?: boolean;
}

export interface MemberProfile extends MemberRow {
	/** Agents: what the live session waits on, from the session read; absent when nothing blocks. */
	blocker?: AgentBlocker;
	title?: string;
	focus?: string;
	/** "Hired 8 Nov · hired by Sam Ortiz" (APPR-5). Absent for people and the built-in HR lead. */
	hired?: { at: string; by?: MemberRef };
	/** Teams this employee leads. */
	leads: TeamRef[];
	/** Allow hiring for the teams it leads (§7.1). */
	allowHiring: { on: boolean; canChange: boolean; reason?: string };
	/** Open work assigned to this member derived from the same profile load (avoids duplicate queue calls). */
	openWork?: {
		total: number;
		items: readonly {
			id: string;
			ref: string;
			title: string;
			status: 'todo' | 'in_progress' | 'blocked';
		}[];
	};
	supervision?: Supervision;
	execution?: ExecutionView;
	/** The open turn, when one exists: a second Run is Busy (RUN-4). */
	openTurn?: {
		id: string;
		/** When it was requested (HQ recorded it); for a running turn, also when it started. */
		startedAt: string;
		/** `accepted`: requested, the office hasn't started it yet. Never described as running until it is. */
		state: TurnState;
	};
	/** Why Run now can't start: paused, not configured, not signed in. */
	cannotStart?: string;
	/** People without an account: an invitation that is still open (Inviting again cancels it). */
	invitePending?: { expiresAt: string };
	viewer: {
		isSelf: boolean;
		/** The owner only: profile Manage, Supervision, Allow hiring. */
		isOwner: boolean;
		/** Pause, offboard, edit an agent: the owner, or a person leading a team above it. */
		canManageAgent: boolean;
		/** The owner or an administrator: invite, new sign-in link, remove access. */
		canManageSignIn: boolean;
		/** COST-7: the owner, or a project manager for their projects. */
		costVisible: boolean;
	};
}

export type StartedByKind =
	| 'run'
	| 'message'
	| 'mention'
	| 'ask'
	| 'handoff'
	| 'assignment'
	| 'answer'
	| 'resume'
	| 'recovery';

export type AttemptOutcome =
	'running' | 'succeeded' | 'failed' | 'switched' | 'cancelled' | 'skipped';

export interface Attempt {
	n: number;
	connection: string;
	model: string;
	startedAt?: string;
	endedAt?: string;
	outcome: AttemptOutcome;
	reason?: string;
	inputTokens?: number;
	outputTokens?: number;
	usageComplete: boolean;
}

/** One logical turn (agent-run-modes-ux §1, RUN-5). */
export interface Turn {
	id: string;
	startedAt: string;
	endedAt?: string;
	startedBy: { kind: StartedByKind; by?: MemberRef; byViewer?: boolean; ref?: string };
	state: TurnState;
	/** The live session's blocker; only the live run carries one. */
	blocker?: AgentBlocker;
	/** The agent's one-line summary. */
	summary?: string;
	failure?: string;
	/** Only when the viewer may see amounts; `undefined` otherwise. */
	cost?: { usd: number; complete: boolean; inYourProjects?: boolean };
	attempts: Attempt[];
	/** Whether a session log can be opened for it. */
	hasLog: boolean;
}

/**
 * What Run now answers (RUN-4): the turn as HQ recorded it and the profile as it stands after the request, so the
 * header's presence, Health and the Runs tab show the same moment. `accepted` means HQ recorded the request and the
 * office has not confirmed a start yet; only `running` (or later) is a started turn.
 */
export interface RunNowResult {
	turn: Turn;
	profile: MemberProfile;
}

export interface ActivityEntry {
	id: string;
	at: string;
	actor: string;
	kind: string;
	text: string;
}

export interface ConversationRow {
	id: string;
	title: string;
	kind: 'channel' | 'direct' | 'thread';
	lastAt: string;
	preview: string;
}

export type WorkState = 'todo' | 'in_progress' | 'in_review' | 'blocked' | 'done';

export interface WorkRow {
	ref: string;
	kind?: 'task' | 'bug' | 'request';
	title: string;
	project?: string;
	assigneeId?: string;
	assignee?: string;
	reporterId?: string;
	requestedByViewer?: boolean;
	closedAt?: string;
	priority?: 'urgent' | 'high' | 'medium' | 'low';
	state: WorkState;
}

export interface RoleView {
	role?: { name: string; revision: number; body: string };
	roleText?: string;
	title?: string;
}

export interface AssignableTask {
	ref: string;
	title: string;
	project?: string;
}

export interface SignInLink {
	url: string;
	expiresAt: string;
}

/**
 * A run's conversation file as its runtime wrote it, one JSON value per line (REQ-05). The proof of concept parses it
 * in the browser with `features/session-log`; in the product the office parses and redacts it, and this read becomes
 * a read of the parsed entries.
 */
export interface SessionFile {
	runId: string;
	memberId: string;
	format: 'claude' | 'codex';
	lines: unknown[];
}

/** A server-parsed and redacted transcript, decoded by the session-log feature. */
export interface SessionTranscriptWire {
	transcript: unknown;
}
