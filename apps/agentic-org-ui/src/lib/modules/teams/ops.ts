import type { TeamsApi } from './api';

/** The team edits the teams API can perform, so the UI offers no control that always errors. */
export interface TeamOps {
	archive: boolean;
}

/** An API that does not say what it supports (the e2e mock) supports everything. */
export const teamOps = (api: Pick<TeamsApi, 'supports'>): TeamOps => ({
	archive: api.supports?.('archive') ?? true
});
