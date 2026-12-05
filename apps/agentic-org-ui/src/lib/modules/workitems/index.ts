// Public entry point for the Work items module (work-items-ux, feature-requests-ux, costs-and-insights-ux §2/§4).
// Routes and other modules import from here rather than reaching into internal feature folders.
export { workItemsApi, type WorkItemsApi } from './api';
export {
	WORK_URL,
	PRIORITY_WORD,
	TYPE_WORD,
	projectHref,
	severityWord,
	taskHref,
	teamHref,
	normalizeRef,
	isRef
} from './present';
export {
	formatCompactDuration,
	formatTaskEffort,
	formatTaskEstimate,
	liveTaskTotalSeconds
} from './task-metrics';
export { stripDraftIdeationMarker } from './ideation';
export type { TaskRow, TaskDetail, TaskType, WorkScope } from './types';
