import type { ProjectsApi } from './api';

/** The project edits the projects API can perform, so the UI offers no control that always errors. */
export interface ProjectOps {
	rename: boolean;
	changeOwnerTeam: boolean;
	repositories: boolean;
	process: boolean;
}

export const ALL_PROJECT_OPS: ProjectOps = {
	rename: true,
	changeOwnerTeam: true,
	repositories: true,
	process: true
};

/** An API that does not say what it supports (the e2e mock) supports everything. */
export const projectOps = (api: Pick<ProjectsApi, 'supports'>): ProjectOps => {
	const can = (op: keyof ProjectOps) => api.supports?.(op) ?? true;
	return {
		rename: can('rename'),
		changeOwnerTeam: can('changeOwnerTeam'),
		repositories: can('repositories'),
		process: can('process')
	};
};
