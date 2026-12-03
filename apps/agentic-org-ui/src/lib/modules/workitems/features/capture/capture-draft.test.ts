import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from 'vitest';
import type { StagedAttachment } from '$lib/components/attachments/model';
import { UNAVAILABLE_MESSAGE } from '$lib/platform/unavailable-api';
import { OUTCOME_UNKNOWN } from '../../budget';
import type { Choices } from '../../types';
import { CaptureDraft, type CapturePayload } from './capture-draft.svelte';

const sessionEnded = vi.hoisted(() => new Set<() => void>());
vi.mock('../../api', () => ({ workItemsApi: {} }));
vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		onSessionEnded: (listener: () => void) => {
			sessionEnded.add(listener);
			return () => sessionEnded.delete(listener);
		}
	}
}));

const team = (id: string) => ({ id, name: `Team ${id}`, path: id });
const project = (id: string, teamId: string) => ({
	id,
	name: `Project ${id}`,
	number: 1,
	ownerTeam: { id: teamId, name: `Team ${teamId}` },
	archived: false
});
const choices = (input: Partial<Choices>) =>
	({ teams: [], employees: [], projects: [], organizationName: 'Acme', ...input }) as Choices;

const ready = (id: string, uploadId: string): StagedAttachment => ({
	localId: id,
	filename: `${id}.png`,
	mimeType: 'image/png',
	byteCount: 10,
	previewUrl: `blob:${id}`,
	status: 'ready',
	uploadId
});

let revoke: MockInstance<(url: string) => void>;

beforeEach(() => {
	revoke = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
});

afterEach(() => {
	vi.restoreAllMocks();
});

describe('CaptureDraft choices', () => {
	it('loads choices and preselects the offered project, reading it when the answer arrives', async () => {
		const draft = new CaptureDraft();
		draft.choicesState = 'error';
		draft.choicesMessage = 'Earlier failure';
		const answer = Promise.withResolvers<Choices>();
		let preferred: string | null = 'project-1';

		const loading = draft.loadChoices(
			() => answer.promise,
			() => preferred,
			() => true
		);
		expect(draft.choicesState).toBe('loading');
		expect(draft.choicesMessage).toBe('');
		preferred = 'project-2';
		const loaded = choices({
			teams: [team('a')],
			projects: [project('project-1', 'a'), project('project-2', 'a')]
		});
		answer.resolve(loaded);
		await loading;

		expect(draft.choicesState).toBe('ready');
		expect(draft.choices).toBe(loaded);
		expect(draft.chosenProjectId).toBe('project-2');
		expect(draft.chosenTeamId).toBe('');
	});

	it('picks a lone team only when nothing is chosen and the project is not offered', async () => {
		const lone = choices({ teams: [team('a')], projects: [project('project-1', 'a')] });

		const fresh = new CaptureDraft();
		await fresh.loadChoices(
			async () => lone,
			() => 'gone',
			() => true
		);
		expect(fresh.chosenTeamId).toBe('a');
		expect(fresh.chosenProjectId).toBe('');

		const scoped = new CaptureDraft();
		scoped.chosenProjectId = 'project-1';
		await scoped.loadChoices(
			async () => lone,
			() => null,
			() => true
		);
		expect(scoped.chosenTeamId).toBe('');

		const several = new CaptureDraft();
		await several.loadChoices(
			async () => choices({ teams: [team('a'), team('b')] }),
			() => null,
			() => true
		);
		expect(several.chosenTeamId).toBe('');
	});

	it('ignores an answer or a failure that arrives after the dialog moved on', async () => {
		const draft = new CaptureDraft();
		let current = true;
		const answer = Promise.withResolvers<Choices>();
		const loading = draft.loadChoices(
			() => answer.promise,
			() => 'project-1',
			() => current
		);
		current = false;
		answer.resolve(choices({ teams: [team('a')], projects: [project('project-1', 'a')] }));
		await loading;

		expect(draft.choices).toBeNull();
		expect(draft.choicesState).toBe('loading');
		expect(draft.chosenProjectId).toBe('');
		expect(draft.chosenTeamId).toBe('');

		const failure = Promise.withResolvers<Choices>();
		current = true;
		const failing = draft.loadChoices(
			() => failure.promise,
			() => null,
			() => current
		);
		current = false;
		failure.reject({ source: 'api', code: 'unsupported', message: 'Not here.' });
		await failing;
		expect(draft.choicesState).toBe('loading');
		expect(draft.choicesMessage).toBe('');
	});

	it('aborts a superseded load and lets only the newer answer land', async () => {
		const draft = new CaptureDraft();
		const signals: AbortSignal[] = [];
		const answers: PromiseWithResolvers<Choices>[] = [];
		const load = (signal: AbortSignal) => {
			signals.push(signal);
			answers.push(Promise.withResolvers<Choices>());
			return answers[answers.length - 1].promise;
		};
		const older = draft.loadChoices(
			load,
			() => null,
			() => true
		);
		const newer = draft.loadChoices(
			load,
			() => null,
			() => true
		);
		expect(signals.map(({ aborted }) => aborted)).toEqual([true, false]);

		answers[0].resolve(choices({ teams: [team('stale')] }));
		await older;
		expect(draft.choicesState).toBe('loading');
		answers[1].resolve(choices({ teams: [team('fresh')] }));
		await newer;
		expect(draft.chosenTeamId).toBe('fresh');
	});

	it('aborts the in-flight load when the session ends and on dispose', async () => {
		const draft = new CaptureDraft();
		const signals: AbortSignal[] = [];
		const start = () =>
			draft.loadChoices(
				(signal) => {
					signals.push(signal);
					return new Promise<Choices>((_, reject) =>
						signal.addEventListener('abort', () => reject(signal.reason))
					);
				},
				() => null,
				() => true
			);
		const ended = start();
		for (const listener of [...sessionEnded]) listener();
		await ended;
		const disposed = start();
		draft.dispose();
		await disposed;
		expect(signals.map(({ aborted }) => aborted)).toEqual([true, true]);
		expect(draft.choicesState).toBe('loading');
		expect(sessionEnded.size).toBe(0);
	});

	it('keeps a choices load running through a create-more reset that keeps the scope', async () => {
		const draft = new CaptureDraft();
		const answer = Promise.withResolvers<Choices>();
		let signal: AbortSignal | undefined;
		const loading = draft.loadChoices(
			(s) => {
				signal = s;
				return answer.promise;
			},
			() => null,
			() => true
		);
		draft.reset(true, null);
		expect(signal?.aborted).toBe(false);
		answer.resolve(choices({ teams: [team('kept')] }));
		await loading;
		expect(draft.choicesState).not.toBe('loading');
	});

	it('classifies failures and drops earlier choices', async () => {
		const draft = new CaptureDraft();
		draft.choices = choices({ teams: [team('a')] });
		const load = (cause: unknown) =>
			draft.loadChoices(
				() => Promise.reject(cause),
				() => null,
				() => true
			);

		await load({ source: 'api', code: 'unsupported', message: 'Not here.' });
		expect(draft.choices).toBeNull();
		expect([draft.choicesState, draft.choicesMessage]).toEqual(['unsupported', 'Not here.']);

		await load({ source: 'api', code: 'unavailable', message: UNAVAILABLE_MESSAGE });
		expect([draft.choicesState, draft.choicesMessage]).toEqual([
			'unavailable',
			UNAVAILABLE_MESSAGE
		]);

		await load(new Error('Boom'));
		expect([draft.choicesState, draft.choicesMessage]).toEqual(['error', 'Boom']);
	});
});

describe('CaptureDraft save outcomes', () => {
	function payload(draft: CaptureDraft): CapturePayload {
		draft.title = '  Checkout fails  ';
		draft.files = [ready('one', 'upload-1'), { ...ready('two', 'upload-2'), status: 'uploading' }];
		return draft.payload('op-1', 'team-a');
	}

	it('sends trimmed fields with only the uploaded attachments', () => {
		const draft = new CaptureDraft();
		const sent = payload(draft);
		expect(sent).toMatchObject({
			operationId: 'op-1',
			type: 'task',
			title: 'Checkout fails',
			teamId: 'team-a',
			attachmentIds: ['upload-1']
		});
	});

	it('keeps an unconfirmed create for replay or a status check, without a new operation', () => {
		const draft = new CaptureDraft();
		draft.operationId = 'op-1';
		const sent = payload(draft);

		expect(
			draft.createFailed({ source: 'api', code: 'unavailable', message: 'Lost.' }, sent)
		).toBeUndefined();
		expect(draft.unconfirmedCreate).toEqual({ payload: sent, replay: true });
		expect(draft.formError).toBe(
			'Save not confirmed. Retry this save to recover the original result.'
		);
		expect(draft.operationId).toBe('op-1');

		const unsent = { ...sent, attachmentIds: [] };
		draft.createFailed({ source: 'api', code: OUTCOME_UNKNOWN, message: 'Unknown.' }, unsent);
		expect(draft.unconfirmedCreate).toEqual({ payload: unsent, replay: false });
		expect(draft.formError).toContain('Check status');
	});

	it('shows a field refusal beside its field and starts a new operation', () => {
		const draft = new CaptureDraft();
		draft.operationId = 'op-1';
		const sent = payload(draft);

		const field = draft.createFailed(
			{ source: 'api', code: 'invalid_argument', message: 'Too long.', field: 'title' },
			sent
		);
		expect(field).toBe('title');
		expect(draft.fieldErrors).toEqual({ title: 'Too long.' });
		expect(draft.operationId).not.toBe('op-1');
		expect(draft.unconfirmedCreate).toBeUndefined();
	});

	it('marks an attachment HQ no longer has and stops replaying the old create', () => {
		const draft = new CaptureDraft();
		const sent = payload(draft);
		draft.unconfirmedCreate = { payload: sent, replay: true };

		draft.createFailed(
			{
				source: 'api',
				code: 'not_found',
				message: 'Gone.',
				unavailableAttachmentId: 'upload-1'
			},
			sent
		);
		expect(draft.unconfirmedCreate).toBeUndefined();
		expect(draft.files[0]).toMatchObject({ status: 'error', error: 'Attachment unavailable.' });
		expect(draft.files[0].uploadId).toBeUndefined();
		expect(draft.formError).toBe('Retry or remove the unavailable attachment before saving.');
	});

	it('keeps an unconfirmed comment attempt for replay and drops it once its files change', () => {
		const draft = new CaptureDraft();
		draft.files = [ready('one', 'upload-1')];
		const attempt = { taskId: 't', text: 'x', attachmentIds: ['upload-1'], operationId: 'op' };

		draft.addFailed({ source: 'api', code: 'timeout', message: 'Slow.' }, attempt);
		expect(draft.addAttempt).toBe(attempt);
		expect(draft.formError).toBe(
			'Comment save not confirmed. Retry to recover the original result.'
		);

		draft.addFailed({ source: 'api', code: 'conflict', message: 'Changed.' }, attempt);
		expect(draft.addAttempt).toBe(attempt);
		expect(draft.formError).toBe('Changed.');

		draft.addFailed(
			{ source: 'api', code: 'not_found', message: 'Gone.', unavailableAttachmentId: 'upload-1' },
			attempt
		);
		expect(draft.addAttempt).toBeUndefined();
		expect(draft.files[0].status).toBe('error');
	});

	it('discards an attempt with a new operation', () => {
		const draft = new CaptureDraft();
		draft.operationId = 'op-1';
		draft.unconfirmedCreate = { payload: payload(draft), replay: false };
		draft.checklistRecovery = { taskRef: 'T-1', steps: ['a'] };
		draft.addAttempt = { taskId: 't', text: 'x', attachmentIds: [], operationId: 'op' };
		draft.formError = 'Failed.';

		draft.discardAttempt();
		expect(draft.unconfirmedCreate).toBeUndefined();
		expect(draft.checklistRecovery).toBeUndefined();
		expect(draft.addAttempt).toBeUndefined();
		expect(draft.formError).toBeUndefined();
		expect(draft.operationId).not.toBe('op-1');
	});
});

describe('CaptureDraft lifecycle', () => {
	it('resets typed fields, keeping or re-seeding the scope', () => {
		const draft = new CaptureDraft();
		Object.assign(draft, {
			title: 'T',
			description: 'D',
			whatHappened: 'W',
			severity: 'high',
			priority: 'urgent',
			chosenProjectId: 'p',
			chosenTeamId: 't',
			assigneeId: 'e',
			draftSteps: ['s'],
			stepInput: 'x',
			mentionedIds: ['m']
		});

		draft.reset(true, 'other');
		expect([draft.title, draft.description, draft.whatHappened]).toEqual(['', '', '']);
		expect([draft.severity, draft.priority]).toEqual([null, 'normal']);
		expect([draft.draftSteps, draft.stepInput, draft.mentionedIds]).toEqual([[], '', []]);
		expect([draft.chosenProjectId, draft.chosenTeamId, draft.assigneeId]).toEqual(['p', 't', 'e']);

		draft.reset(false, 'other');
		expect([draft.chosenProjectId, draft.chosenTeamId, draft.assigneeId]).toEqual([
			'other',
			'',
			''
		]);
		draft.reset(false, null);
		expect(draft.chosenProjectId).toBe('');
	});

	it('keeps a partly saved checklist, releasing the attachments already filed', () => {
		const draft = new CaptureDraft();
		draft.files = [ready('one', 'upload-1')];
		draft.draftSteps = ['a'];
		draft.stepInput = 'b\n\n c ';
		expect(draft.checklistInput).toEqual(['a', 'b', 'c']);

		draft.editRejectedChecklistStep('ignored');
		expect(draft.checklistRecovery).toBeUndefined();
		draft.preserveChecklist('T-1', {
			steps: ['b'],
			rejectedStep: { text: 'c', reason: 'Too long' }
		});
		expect(draft.files).toEqual([]);
		expect(revoke).toHaveBeenCalledWith('blob:one');
		draft.editRejectedChecklistStep('c, shorter');
		expect(draft.checklistRecovery).toEqual({
			taskRef: 'T-1',
			steps: ['b'],
			rejectedStep: { text: 'c, shorter', reason: 'Too long' }
		});
	});

	it('tells only the current saved-listener about a save that finished while away', () => {
		const draft = new CaptureDraft();
		const earlier = vi.fn();
		const later = vi.fn();
		const stopEarlier = draft.observeSaved(earlier);
		draft.observeSaved(later);
		stopEarlier();
		draft.files = [ready('one', 'upload-1')];

		draft.completeWhileAway('T-1 saved.');
		expect(earlier).not.toHaveBeenCalled();
		expect(later).toHaveBeenCalledExactlyOnceWith('T-1 saved.');
		expect(draft.files).toEqual([]);
		expect(revoke).toHaveBeenCalledWith('blob:one');
	});

	it('stops notifying once its listener unsubscribes', () => {
		const draft = new CaptureDraft();
		const listener = vi.fn();
		draft.observeSaved(listener)();

		draft.completeWhileAway('T-1 saved.');
		expect(listener).not.toHaveBeenCalled();
	});
});
