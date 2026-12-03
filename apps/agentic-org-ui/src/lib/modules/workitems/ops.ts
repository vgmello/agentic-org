import type { WorkItemsApi } from './api';

/** The request and task edits the work items API can perform, so the UI offers no control that always errors. */
export interface WorkItemOps {
	askForChanges: boolean;
	merge: boolean;
	linkWhy: boolean;
}

/** An API that does not say what it supports (the e2e mock) supports everything. */
export const workItemOps = (api: Pick<WorkItemsApi, 'supports'>): WorkItemOps => {
	const can = (op: keyof WorkItemOps) => api.supports?.(op) ?? true;
	return { askForChanges: can('askForChanges'), merge: can('merge'), linkWhy: can('linkWhy') };
};
