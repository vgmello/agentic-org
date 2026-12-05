// T-A645: Ask for changes, Merge into… and Link document… are offered only when the work items API can do them.
import { describe, expect, it } from 'vitest';
import { workItemsApi } from './api';
import { workItemOps } from './ops';

describe('request and task edits follow what the work items API can perform', () => {
	it('the gateway work items API supports none of the three', () => {
		expect(workItemOps(workItemsApi)).toEqual({
			askForChanges: false,
			merge: false,
			linkWhy: false
		});
		expect(workItemsApi.supports?.('merge')).toBe(false);
	});
	it('an API that does not report support (the mock) keeps all three', () => {
		expect(workItemOps({})).toEqual({ askForChanges: true, merge: true, linkWhy: true });
	});
});
