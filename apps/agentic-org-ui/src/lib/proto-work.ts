// Work items (tasks, bugs, requests), as ada's W7 design specifies `org_proto::work` (docs/design/tasks-projects-docs.md
// §4). A mirror to build against until the Rust types land in crates/org-proto; replace it with the real shapes then.
// Unknown enum values from a newer office decode as 'unknown' and are never written.

export type ItemKind = 'task' | 'bug' | 'request' | 'unknown';
export type ItemStatus =
	| 'todo'
	| 'in_progress'
	| 'blocked'
	| 'done'
	| 'new'
	| 'triaged'
	| 'fixed'
	| 'closed'
	| 'routed'
	| 'scoping'
	| 'scoped'
	| 'approved'
	| 'declined'
	| 'merged'
	| 'unknown';
export type Resolution =
	'completed' | 'cancelled' | 'verified' | 'duplicate' | 'wont_fix' | 'cant_reproduce' | 'unknown';
export type Priority = 'urgent' | 'high' | 'normal' | 'low' | 'unknown';
export type Severity = 'critical' | 'major' | 'minor' | 'trivial' | 'unknown';
export type RequestKind = 'feature' | 'change' | 'technical' | 'question' | 'unknown';
export type RoutedBy = 'person' | 'rule' | 'copilot' | 'unknown';
export type LinkKind =
	'fixes' | 'part_of' | 'from_request' | 'reported_from' | 'relates_to' | 'pays_back' | 'unknown';
export type LinkTarget =
	{ type: 'item'; item_id: string } | { type: 'doc'; project_id: string; doc_key: string };
export type CommentKind = 'note' | 'question' | 'answer' | 'unknown';

/** A position in an office's work feed. A different `incarnation` means: take a fresh snapshot. */
export interface WorkPosition {
	incarnation: number;
	seq: number;
}

export interface ChecklistCounts {
	total: number;
	done: number;
	required_left: number;
}

/** What lists, boards and live updates need. No long text. */
export interface WorkItemSummary {
	id: string;
	kind: ItemKind;
	project_id?: string;
	/** Empty until HQ assigns it ("Pending · short id"). */
	number?: number;
	short_id: string;
	title: string;
	status: ItemStatus;
	resolution?: Resolution;
	priority?: Priority;
	/** Whole points when estimated (`TaskView.effort`); omitted when unset. */
	effort?: number;
	assignee_id?: string;
	created_by: string;
	created_at: string;
	updated_at: string;
	team_id?: string;
	feature_id?: string;
	blocked_reason?: string;
	area_id?: string;
	severity?: Severity;
	severity_confirmed: boolean;
	reopen_count: number;
	duplicate_of?: string;
	request_kind?: RequestKind;
	/** A task: the bugs it fixes. A bug: its fix tasks. */
	fixes: string[];
	fixed_by: string[];
	checklist: ChecklistCounts;
	done_anyway: boolean;
	owner_office_id: string;
	generation: number;
	version: number;
	deleted: boolean;
}

export interface ChecklistStep {
	id: string;
	text: string;
	required: boolean;
	done: boolean;
	task_id?: string;
	checked_by?: string;
	checked_at?: string;
	version: number;
}

export interface WorkLink {
	id: string;
	from_item_id: string;
	kind: LinkKind;
	to: LinkTarget;
	created_by: string;
	created_at: string;
	target_deleted: boolean;
}

export interface DoneAnyway {
	reason: string;
	steps: string[];
}

/** All durations in milliseconds. */
export interface TimeFigures {
	lead_ms: number;
	cycle_ms?: number;
	/** Present only when working time is tracked. */
	working_ms?: number;
	waiting_on_owner_ms: number;
	blocked_ms: number;
	/** Present only when working time is tracked. */
	idle_ms?: number;
	/** lead - waiting on the owner - blocked: working and idle together while working time is untracked (ada/proto-work-p1 @ 6a17a70). */
	rest_ms: number;
	/** "so far": the item is still open. */
	open: boolean;
	rounds: number;
	as_of: string;
}

/** One item in full (`work.get`). */
export interface WorkItem {
	summary: WorkItemSummary;
	backlinks_more: boolean;
	watchers_more: boolean;
	description?: string;
	definition_of_done?: string;
	branch?: string;
	done_anyway_detail?: DoneAnyway;
	what_happened?: string;
	expected?: string;
	steps?: string;
	environment?: string;
	closed_reason?: string;
	text?: string;
	/** Request: why this scoper (at most 500 characters). */
	route_reason?: string;
	routed_by?: RoutedBy;
	/** Request: set when scoped. */
	outcome?: RequestOutcome;
	/** Request: set exactly when merged. */
	merged_into?: string;
	/** Request: set exactly when declined. */
	decline_reason?: string;
	checklist: ChecklistStep[];
	links: WorkLink[];
	backlinks: WorkLink[];
	watchers: string[];
	time: TimeFigures;
	suggested_triager?: string;
	suggested_verifier?: string;
}

export type WorkStatus = 'committed' | 'queued' | 'unknown';

/** The answer to every write: the position, and every item the call changed, whole, after the change. */
export interface WorkAccepted {
	status: WorkStatus;
	position?: WorkPosition;
	items: WorkItemSummary[];
}

export interface WorkSnapshot {
	position: WorkPosition;
	items: WorkItemSummary[];
	next_cursor?: string;
}

export interface NewStep {
	step_id: string;
	text: string;
	required: boolean;
}

export type FeatureOutcome =
	| { type: 'new'; feature_id: string }
	| { type: 'extends'; feature_id: string }
	| { type: 'unknown' };

export interface DocRef {
	project_id: string;
	doc_key: string;
}

/** A task a scoped request proposes. At most 50 per outcome. */
export interface DraftTask {
	draft_id: string;
	title: string;
	description?: string;
	assignee_id?: string;
	team_id?: string;
	priority?: Priority;
}

export interface Estimate {
	effort?: string;
	cost_usd_cents_min?: number;
	cost_usd_cents_max?: number;
}

export interface RequestOutcome {
	feature?: FeatureOutcome;
	docs: DocRef[];
	draft_tasks: DraftTask[];
	estimate?: Estimate;
}
