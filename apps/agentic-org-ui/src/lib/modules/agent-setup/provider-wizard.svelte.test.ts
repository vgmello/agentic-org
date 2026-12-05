import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { GatewayReply } from '$lib/platform/http/gateway-errors';
import {
	INVALID_SLUG_ERROR,
	ProviderWizard,
	SECRET_SLUG_ERROR,
	looksLikeSecret,
	validateConnectionSlug,
	type ProviderWizardDeps
} from './provider-wizard.svelte';

const sessionEnded = vi.hoisted(() => new Set<() => void>());
vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		onSessionEnded: (listener: () => void) => {
			sessionEnded.add(listener);
			return () => sessionEnded.delete(listener);
		},
		controller: () => ({ submit: () => Promise.reject(new Error('unused')) })
	}
}));

type Call = { path: string; body: Record<string, unknown>; signal?: AbortSignal };

function setup(replies: (call: Call, n: number) => Promise<GatewayReply>) {
	const calls: Call[] = [];
	let id = 0;
	const deps: ProviderWizardDeps = {
		submit: (path, body, signal) => {
			const call = { path, body: body as Record<string, unknown>, signal };
			calls.push(call);
			return replies(call, calls.length);
		},
		newId: () => `id-${++id}`
	};
	return { wizard: new ProviderWizard(() => 'org 1', deps), calls };
}

const ok = (id = 'conn-9'): GatewayReply => ({
	status: 200,
	body: { result: { connection_id: id, default_profile_id: 'prof-9', revision: 1, generation: 1 } }
});
const refused = (status: number, error: Record<string, unknown>): GatewayReply => ({
	status,
	body: { error }
});

function fill(w: ProviderWizard) {
	w.kind = 'claude';
	w.name = 'Claude team';
	w.key = 'claude-team';
	w.subscriptionIdentity = 'team@example.com';
}
function toReview(w: ProviderWizard) {
	fill(w);
	w.next();
	w.next();
}

beforeEach(() => sessionEnded.clear());

describe('ProviderWizard steps', () => {
	it('goes Provider → Details → Review with Back keeping what was typed', () => {
		const { wizard } = setup(() => Promise.resolve(ok()));
		expect(wizard.step).toBe('provider');
		expect(wizard.canGoBack).toBe(false);
		fill(wizard);
		expect(wizard.next()).toBe(true);
		expect(wizard.step).toBe('details');
		expect(wizard.next()).toBe(true);
		expect(wizard.step).toBe('review');
		expect(wizard.next()).toBe(false);
		wizard.back();
		wizard.back();
		expect(wizard.step).toBe('provider');
		wizard.back();
		expect(wizard.step).toBe('provider');
		expect([wizard.kind, wizard.name, wizard.key]).toEqual([
			'claude',
			'Claude team',
			'claude-team'
		]);
	});

	it('blocks Next until the required fields are valid', () => {
		const { wizard } = setup(() => Promise.resolve(ok()));
		expect(wizard.next()).toBe(false);
		expect(wizard.fieldErrors.kind).toBeTruthy();
		wizard.kind = 'codex';
		expect(wizard.next()).toBe(true);
		expect(wizard.next()).toBe(false);
		expect(Object.keys(wizard.fieldErrors).sort()).toEqual(['key', 'name', 'subscriptionIdentity']);
		wizard.name = 'Codex';
		wizard.key = 'two\nlines';
		wizard.maxConcurrentTurns = '1001';
		expect(wizard.next()).toBe(false);
		expect(Object.keys(wizard.fieldErrors).sort()).toEqual([
			'key',
			'maxConcurrentTurns',
			'subscriptionIdentity'
		]);
		wizard.maxConcurrentTurns = '0';
		wizard.next();
		expect(wizard.fieldErrors.maxConcurrentTurns).toBeTruthy();
		expect(wizard.step).toBe('details');
	});

	it('hides characters exactly as the server does', () => {
		const { wizard } = setup(() => Promise.resolve(ok()));
		fill(wizard);
		wizard.next();
		wizard.name = 'Team \u{1f469}\u200d\u{1f4bb}';
		expect(wizard.next()).toBe(true);
		wizard.back();
		for (const bad of ['a\u2066b', 'a\u206fb', 'a\u{e0041}b', 'a\u200bb']) {
			wizard.name = bad;
			expect(wizard.next()).toBe(false);
			expect(wizard.fieldErrors.name).toBeTruthy();
		}
	});

	it('requires the subscription identity that subscription_cli needs, in Details', () => {
		const { wizard } = setup(() => Promise.resolve(ok()));
		fill(wizard);
		wizard.subscriptionIdentity = '   ';
		wizard.next();
		expect(wizard.next()).toBe(false);
		expect(wizard.step).toBe('details');
		expect(wizard.fieldErrors.subscriptionIdentity).toBeTruthy();
		wizard.subscriptionIdentity = 'team@example.com';
		expect(wizard.next()).toBe(true);
	});

	it('does not submit an incomplete wizard and returns to the first bad step', async () => {
		const { wizard, calls } = setup(() => Promise.resolve(ok()));
		wizard.kind = 'claude';
		expect(await wizard.submit()).toBe(false);
		expect(calls).toHaveLength(0);
		expect(wizard.step).toBe('details');
	});
});

describe('connection slug & secret-shape validation', () => {
	it('accepts valid 2–48 char lowercase alphanumeric/hyphen slugs', () => {
		for (const valid of ['claude-api', 'a1', '0-prod', 'a' + 'b'.repeat(47), '  claude-api  ']) {
			expect(looksLikeSecret(valid), valid).toBe(false);
			expect(validateConnectionSlug(valid), valid).toBeUndefined();
		}
	});

	it('rejects slugs failing the canonical backend regex', () => {
		expect(validateConnectionSlug('')).toBe('Enter a connection slug.');
		expect(validateConnectionSlug('   ')).toBe('Enter a connection slug.');
		for (const invalid of [
			'a',
			'Claude-Api',
			'claude_api',
			'a' + 'b'.repeat(48),
			'-claude',
			'claude api',
			'two\nlines'
		]) {
			expect(looksLikeSecret(invalid), invalid).toBe(false);
			expect(validateConnectionSlug(invalid), invalid).toBe(INVALID_SLUG_ERROR);
		}
	});

	it('detects all 5 secret-shaped prefixes without echoing the input in errors', () => {
		const syntheticSecrets = [
			'sk-test-dummy-not-a-real-key',
			'  sk-test-dummy-not-a-real-key  ',
			'ghp_dummy',
			'AIzaDummy',
			'xoxb-dummy',
			'Bearer dummy-header',
			'bearer dummy-header'
		];
		for (const value of syntheticSecrets) {
			expect(looksLikeSecret(value), value).toBe(true);
			const message = validateConnectionSlug(value);
			expect(message, value).toBe(SECRET_SLUG_ERROR);
			expect(message).not.toContain(value.trim());
		}
	});

	it('flags wizard.keyLooksLikeSecret immediately and blocks Next and Submit with zero HTTP calls', async () => {
		const { wizard, calls } = setup(() => Promise.resolve(ok()));
		fill(wizard);
		wizard.next();
		expect(wizard.step).toBe('details');
		expect(wizard.keyLooksLikeSecret).toBe(false);

		const syntheticSecret = 'sk-test-dummy-not-a-real-key';
		wizard.key = syntheticSecret;
		// Immediate reactive signal before clicking Next.
		expect(wizard.keyLooksLikeSecret).toBe(true);
		expect(wizard.next()).toBe(false);
		expect(wizard.step).toBe('details');
		expect(wizard.fieldErrors.key).toBe(SECRET_SLUG_ERROR);
		expect(wizard.fieldErrors.key).not.toContain(syntheticSecret);

		// Even direct submit() is blocked with zero network requests.
		expect(await wizard.submit()).toBe(false);
		expect(calls).toHaveLength(0);
		expect(wizard.step).toBe('details');

		// Replacing with a valid slug immediately clears the secret signal and allows Next.
		wizard.key = 'claude-api';
		wizard.clearFieldError('key');
		expect(wizard.keyLooksLikeSecret).toBe(false);
		expect(wizard.fieldErrors.key).toBeUndefined();
		expect(wizard.next()).toBe(true);
		expect(wizard.step).toBe('review');
	});
});

describe('ProviderWizard submit', () => {
	it('creates with a key, sends no credential and returns the server-minted id', async () => {
		const { wizard, calls } = setup(() => Promise.resolve(ok('office-minted')));
		toReview(wizard);
		expect(await wizard.submit()).toBe(true);
		expect(wizard.createdId).toBe('office-minted');
		expect(wizard.status).toBe('created');
		expect(calls[0].path).toBe('/api/v1/organizations/org%201/provider-connections');
		expect(calls[0].body).toEqual({
			command_id: 'id-1',
			key: 'claude-team',
			name: 'Claude team',
			provider_type: 'anthropic',
			runtime_driver: 'claude',
			auth_mode: 'subscription_cli',
			subscription_identity: 'team@example.com',
			max_concurrent_turns: 1
		});
		expect(calls[0].body).not.toHaveProperty('connection_id');
		expect(calls[0].body).not.toHaveProperty('default_profile_id');
		expect(JSON.stringify(calls[0].body)).not.toMatch(/secret|password|token|api_key"/);
		expect(calls[0].signal).toBeInstanceOf(AbortSignal);
	});

	it('sends a field error back to the step that owns the field, and the next submit is a new action', async () => {
		const { wizard, calls } = setup((_, n) =>
			Promise.resolve(
				n === 1
					? refused(422, { code: 'invalid_request', field: 'key', message: 'That key is taken.' })
					: ok()
			)
		);
		toReview(wizard);
		expect(await wizard.submit()).toBe(false);
		expect(wizard.step).toBe('details');
		expect(wizard.fieldErrors.key).toBe('That key is taken.');
		wizard.key = 'claude-two';
		wizard.next();
		expect(await wizard.submit()).toBe(true);
		expect(calls[1].body.command_id).not.toBe(calls[0].body.command_id);
	});

	it('sends a provider field error back to the Provider step', async () => {
		const { wizard } = setup(() =>
			Promise.resolve(
				refused(400, { code: 'invalid_request', field: 'runtime_driver', message: 'No.' })
			)
		);
		toReview(wizard);
		await wizard.submit();
		expect(wizard.step).toBe('provider');
		expect(wizard.fieldErrors.kind).toBe('No.');
	});

	it('keeps a field-less refusal on Review as a form error', async () => {
		const { wizard } = setup(() =>
			Promise.resolve(refused(403, { code: 'not_authorized', message: 'Not allowed.' }))
		);
		toReview(wizard);
		await wizard.submit();
		expect(wizard.step).toBe('review');
		expect(wizard.formError).toBe('Not allowed.');
	});

	it('retries an unconfirmed submit with the same idempotency key and no client entity ids', async () => {
		const { wizard, calls } = setup((_, n) =>
			n === 1 ? Promise.reject(new Error('network')) : Promise.resolve(ok())
		);
		toReview(wizard);
		expect(await wizard.submit()).toBe(false);
		expect(wizard.formError).toBeTruthy();
		expect(await wizard.submit()).toBe(true);
		expect(calls[1].body.command_id).toBe(calls[0].body.command_id);
		expect(calls[1].body).not.toHaveProperty('connection_id');
		expect(calls[1].body).not.toHaveProperty('default_profile_id');
	});

	it('also keeps the key after a 5xx', async () => {
		const { wizard, calls } = setup((_, n) =>
			Promise.resolve(n === 1 ? refused(503, { code: 'unavailable', message: '' }) : ok())
		);
		toReview(wizard);
		await wizard.submit();
		await wizard.submit();
		expect(calls[1].body.command_id).toBe(calls[0].body.command_id);
	});
});

describe('ProviderWizard cancellation', () => {
	it('aborts the call on dispose and ignores its late answer', async () => {
		const late = Promise.withResolvers<GatewayReply>();
		const { wizard, calls } = setup(() => late.promise);
		toReview(wizard);
		const running = wizard.submit();
		wizard.dispose();
		expect(calls[0].signal?.aborted).toBe(true);
		late.resolve(ok());
		expect(await running).toBe(false);
		expect(wizard.createdId).toBeUndefined();
		expect(wizard.status).toBe('editing');
		expect(sessionEnded.size).toBe(0);
	});

	it('aborts the call when the session ends', async () => {
		const late = Promise.withResolvers<GatewayReply>();
		const { wizard, calls } = setup(() => late.promise);
		toReview(wizard);
		const running = wizard.submit();
		for (const listener of [...sessionEnded]) listener();
		expect(calls[0].signal?.aborted).toBe(true);
		late.resolve(ok());
		await running;
		expect(wizard.createdId).toBeUndefined();
		expect(wizard.status).toBe('editing');
	});

	it('cancels a superseded submit and settles only on the newer one', async () => {
		const first = Promise.withResolvers<GatewayReply>();
		const second = Promise.withResolvers<GatewayReply>();
		const { wizard, calls } = setup((_, n) => (n === 1 ? first.promise : second.promise));
		toReview(wizard);
		const a = wizard.submit();
		const b = wizard.submit();
		expect(calls[0].signal?.aborted).toBe(true);
		expect(calls[1].signal?.aborted).toBe(false);
		expect(calls[1].body.command_id).toBe(calls[0].body.command_id);
		first.resolve(ok('stale'));
		expect(await a).toBe(false);
		expect(wizard.createdId).toBeUndefined();
		expect(wizard.status).toBe('submitting');
		second.resolve(ok('fresh'));
		expect(await b).toBe(true);
		expect(wizard.createdId).toBe('fresh');
	});
});
