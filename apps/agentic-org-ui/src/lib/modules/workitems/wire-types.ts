export interface WireProject {
	id: string;
	number: number;
	name: string;
	owner_team_id: string;
	archived: boolean;
}

export interface WireTaskDetails {
	definition_of_done?: string;
	what_happened?: string;
	expected?: string;
	steps?: string;
	environment?: string;
	severity_confirmed?: boolean;
	reopen_count?: number;
	duplicate_of_task_id?: string;
	closed_reason?: string;
	request_text?: string;
	route_reason?: string;
	routing_source?: string;
	merged_into_task_id?: string;
	suggested_triager_id?: string;
	suggested_verifier_id?: string;
}

export interface WireTaskView {
	id: string;
	key: string;
	revision: number;
	team_id: string;
	assigned_team_id?: string | null;
	project_id?: string | null;
	type: string;
	title: string;
	status: string;
	assignee_id?: string | null;
	body_markdown?: string;
	priority: string;
	effort?: number | null;
	severity?: string | null;
	resolution?: string | null;
	final_summary?: { text: string; at: string; by_kind: string; by_id: string } | null;
	blocked_reason?: string | null;
	reference_files?: string[];
	modified_files?: string[];
	details?: WireTaskDetails | null;
	created_at?: string | null;
	created_by_kind?: string;
	created_by_id?: string | null;
	updated_at?: string | null;
	updated_by_kind?: string;
	updated_by_id?: string | null;
	checklist_total?: number;
	checklist_done?: number;
	labels?: string[];
}

export interface WireChecklistStep {
	id: string;
	position: number;
	text: string;
	required: boolean;
	done: boolean;
	linked_task_id?: string | null;
	checked_by_employee_id?: string | null;
	checked_at?: string | null;
	revision: number;
}

export interface WireTaskComment {
	attachments?: unknown;
	id: string;
	position: number;
	author_id: string;
	created_at: string;
	body_markdown: string;
}

export interface WireTaskRefSummary {
	id: string;
	key: string;
	title: string;
	type: string;
	status: string;
}

export interface WireTaskEvent {
	task_id: string;
	revision: number;
	occurred_at?: string | null;
	actor_kind?: string;
	actor_id?: string | null;
	change?: Record<string, unknown>;
}

export interface WireTaskInspect {
	attachments?: unknown;
	task: WireTaskView;
	checklist?: WireChecklistStep[];
	comments?: WireTaskComment[];
	depends_on_tasks?: WireTaskRefSummary[];
	dependent_tasks?: WireTaskRefSummary[];
	history?: WireTaskEvent[];
	run?: unknown;
}

export interface WirePrivateNote {
	id: string;
	task_id: string;
	author_id: string;
	revision: number;
	body_markdown: string;
	created_at: string;
	updated_at: string;
	editable: boolean;
}
