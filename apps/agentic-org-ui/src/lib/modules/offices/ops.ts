import type { OfficesApi } from './api';

/** The office edits the offices API can perform, so the UI offers no control that always errors. */
export interface OfficeOps {
	rename: boolean;
}

/** An API that does not say what it supports (the e2e mock) supports everything. */
export const officeOps = (api: Pick<OfficesApi, 'supports'>): OfficeOps => ({
	rename: api.supports?.('rename') ?? true
});
