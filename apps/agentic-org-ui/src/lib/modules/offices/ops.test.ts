// T-A645: Office Rename is offered only when the offices API can perform it.
import { describe, expect, it } from 'vitest';
import { officesApi } from './api';
import { officeOps } from './ops';

describe('office edits follow what the offices API can perform', () => {
	it('the gateway offices API cannot rename an office', () => {
		expect(officeOps(officesApi)).toEqual({ rename: false });
	});
	it('an API that does not report support (the mock) keeps Rename', () => {
		expect(officeOps({})).toEqual({ rename: true });
	});
});
