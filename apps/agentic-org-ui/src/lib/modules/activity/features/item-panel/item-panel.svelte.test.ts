import { afterEach, describe, expect, it, vi } from 'vitest';
import type { TaskDetail } from '$lib/modules/workitems';
import { ItemPanelController } from './item-panel.svelte';

const app = vi.hoisted(() => ({ sessionEnded: new Set<() => void>() }));
vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		onSessionEnded: (listener: () => void) => {
			app.sessionEnded.add(listener);
			return () => app.sessionEnded.delete(listener);
		}
	}
}));

type Call = {
	ref: string;
	signal: AbortSignal | undefined;
	resolve: (task: TaskDetail) => void;
	reject: (error: unknown) => void;
};

function setup() {
	const calls: Call[] = [];
	const task = vi.fn(
		(_org: string, ref: string, signal?: AbortSignal) =>
			new Promise<TaskDetail>((resolve, reject) => calls.push({ ref, signal, resolve, reject }))
	);
	const org = { id: 'org-1' };
	const panel = new ItemPanelController({ organizationId: () => org.id, api: { task } });
	return { calls, task, panel, org };
}

const detail = (ref: string) => ({ ref, title: `Task ${ref}` }) as unknown as TaskDetail;
const flush = () => new Promise((r) => setTimeout(r, 0));

afterEach(() => app.sessionEnded.clear());

describe('ItemPanelController', () => {
	it('starts idle and loads the task for ?item=', async () => {
		const { calls, task, panel } = setup();
		expect(panel.state).toEqual({ phase: 'idle' });
		panel.open('T-A42');
		expect(panel.state).toEqual({ phase: 'loading', key: 'T-A42' });
		expect(task).toHaveBeenCalledWith('org-1', 'T-A42', calls[0].signal);
		calls[0].resolve(detail('T-A42'));
		await flush();
		expect(panel.state).toEqual({ phase: 'ready', key: 'T-A42', task: detail('T-A42') });
		panel.open(null);
		expect(panel.state).toEqual({ phase: 'idle' });
	});

	it('does not reload for the same key', () => {
		const { task, panel } = setup();
		panel.open('T-A42');
		panel.open('T-A42');
		expect(task).toHaveBeenCalledTimes(1);
	});

	it('reloads the same key when the organization changes', async () => {
		const { calls, task, panel, org } = setup();
		panel.open('T-A42');
		calls[0].resolve(detail('T-A42'));
		await flush();
		org.id = 'org-2';
		panel.open('T-A42');
		expect(task).toHaveBeenLastCalledWith('org-2', 'T-A42', calls[1].signal);
		expect(panel.state).toEqual({ phase: 'loading', key: 'T-A42' });
		calls[1].resolve(detail('T-A42'));
		await flush();
		expect(panel.state).toMatchObject({ phase: 'ready', key: 'T-A42' });
	});

	it('normalizes the case of a typed key', () => {
		const { task, panel } = setup();
		panel.open(' t-a42 ');
		expect(task).toHaveBeenCalledWith('org-1', 'T-A42', expect.anything());
	});

	it('aborts the previous load when ?item= changes and ignores its late result', async () => {
		const { calls, panel } = setup();
		panel.open('T-A1');
		panel.open('T-A2');
		expect(calls[0].signal?.aborted).toBe(true);
		expect(calls[1].signal?.aborted).toBe(false);
		calls[0].resolve(detail('T-A1'));
		await flush();
		expect(panel.state).toEqual({ phase: 'loading', key: 'T-A2' });
		calls[1].resolve(detail('T-A2'));
		await flush();
		expect(panel.state).toMatchObject({ phase: 'ready', key: 'T-A2' });
	});

	it('ignores a stale failure', async () => {
		const { calls, panel } = setup();
		panel.open('T-A1');
		panel.open('T-A2');
		calls[0].reject({ source: 'api', code: 'unavailable', message: 'late' });
		await flush();
		expect(panel.state).toEqual({ phase: 'loading', key: 'T-A2' });
	});

	it('aborts and ignores the result after dispose', async () => {
		const { calls, panel } = setup();
		panel.open('T-A1');
		panel.dispose();
		expect(calls[0].signal?.aborted).toBe(true);
		expect(app.sessionEnded.size).toBe(0);
		calls[0].resolve(detail('T-A1'));
		await flush();
		expect(panel.state).toEqual({ phase: 'idle' });
		panel.open('T-A2');
		expect(panel.state).toEqual({ phase: 'idle' });
	});

	it('aborts and goes idle when the session ends', async () => {
		const { calls, panel } = setup();
		panel.open('T-A1');
		expect(app.sessionEnded.size).toBe(1);
		for (const listener of app.sessionEnded) listener();
		expect(calls[0].signal?.aborted).toBe(true);
		calls[0].resolve(detail('T-A1'));
		await flush();
		expect(panel.state).toEqual({ phase: 'idle' });
	});

	it.each(['bogus', 'T-', 'T-ABCD1', 'x T-A1', 'T-A1/../'])(
		'treats the invalid key %j as not_found without a request',
		(key) => {
			const { task, panel } = setup();
			panel.open(key);
			expect(panel.state).toEqual({ phase: 'not_found', key });
			expect(task).not.toHaveBeenCalled();
		}
	);

	it.each(['not_found', 'not_authorized'])('shows %s as not_found', async (code) => {
		const { calls, panel } = setup();
		panel.open('T-A9');
		calls[0].reject({ source: 'api', code, message: 'You may not read this task.' });
		await flush();
		expect(panel.state).toEqual({ phase: 'not_found', key: 'T-A9' });
	});

	it('keeps the structured code of any other failure', async () => {
		const { calls, panel } = setup();
		panel.open('T-A9');
		calls[0].reject({ source: 'api', code: 'unavailable', message: 'Try again.' });
		await flush();
		expect(panel.state).toEqual({
			phase: 'error',
			key: 'T-A9',
			code: 'unavailable',
			message: 'Try again.'
		});
	});
});
