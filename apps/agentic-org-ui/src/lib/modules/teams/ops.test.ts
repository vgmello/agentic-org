// T-A645: Team Archive is offered only when the teams API can perform it.
import { describe, expect, it } from 'vitest';
import { teamsApi } from './api';
import { teamOps } from './ops';

describe('team edits follow what the teams API can perform', () => {
	it('the gateway teams API cannot archive a team', () => {
		expect(teamOps(teamsApi)).toEqual({ archive: false });
	});
	it('an API that does not report support (the mock) keeps Archive', () => {
		expect(teamOps({})).toEqual({ archive: true });
	});
});
