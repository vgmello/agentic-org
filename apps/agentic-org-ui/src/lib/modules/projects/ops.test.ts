// T-A645: Project edits the gateway has no route for are not offered; the mock keeps them.
import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import { projectsApi } from './api';
import { ALL_PROJECT_OPS, projectOps } from './ops';
import ProcessSelect from './components/ProcessSelect.svelte';

const selectHtml = (offered?: boolean) =>
	render(ProcessSelect, {
		props: {
			id: 'p',
			organizationId: 'o',
			projectId: null,
			value: '',
			...(offered === undefined ? {} : { offered })
		}
	}).body;

describe('project edits follow what the projects API can perform', () => {
	it('the gateway projects API supports none of the four', () => {
		expect(projectOps(projectsApi)).toEqual({
			rename: false,
			changeOwnerTeam: false,
			repositories: false,
			process: false
		});
	});
	it('an API that does not report support (the mock) keeps all four', () => {
		expect(projectOps({})).toEqual(ALL_PROJECT_OPS);
	});
	it('the process select is not rendered with the gateway API, and is with the mock', () => {
		expect(selectHtml()).not.toContain('Development process');
		expect(selectHtml(projectOps({}).process)).toContain('Development process');
	});
});
