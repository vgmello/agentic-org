import { describe, expect, it } from 'vitest';
import type { ConnectionDisplay } from '../../connections-present';
import {
	authModeLabel,
	officesText,
	overallStatus,
	providerLabel,
	readinessTone,
	readinessWord,
	sortConnections
} from './words';

describe('readiness words', () => {
	it.each([
		['ready', 'Ready', 'ok'],
		['auth_expired', 'Sign-in expired', 'owner'],
		['unavailable', 'Unavailable', 'bad'],
		['unknown', 'Not verified', 'neutral'],
		[undefined, 'Not reported', 'neutral']
	] as const)('%s reads %s', (status, word, tone) => {
		expect(readinessWord(status)).toBe(word);
		expect(readinessTone(status)).toBe(tone);
	});

	it('is Ready when any office is ready, else the most urgent state, else unreported', () => {
		const o = (status?: 'ready' | 'unknown' | 'auth_expired' | 'unavailable') => ({
			officeId: 'o',
			modelCount: 0,
			...(status ? { status } : {})
		});
		expect(overallStatus([o('unavailable'), o('ready')])).toBe('ready');
		expect(overallStatus([o('unknown'), o('unavailable'), o('auth_expired')])).toBe('auth_expired');
		expect(overallStatus([o()])).toBeUndefined();
		expect(overallStatus([])).toBeUndefined();
	});
});

describe('offices and provider words', () => {
	it('counts ready offices out of those bound', () => {
		expect(officesText([])).toBe('Not bound to an office');
		expect(officesText([{ officeId: 'a', status: 'ready', modelCount: 1 }])).toBe(
			'1 of 1 office ready'
		);
		expect(
			officesText([
				{ officeId: 'a', status: 'ready', modelCount: 1 },
				{ officeId: 'b', modelCount: 0 }
			])
		).toBe('1 of 2 offices ready');
	});

	it('names a known provider kind and passes another through', () => {
		expect(providerLabel('claude')).toBe('Claude Code');
		expect(providerLabel('future-cli')).toBe('future-cli');
	});

	it('names known auth modes and passes unknown values through', () => {
		expect(authModeLabel('subscription_cli')).toBe('Subscription CLI');
		expect(authModeLabel('api_key')).toBe('API key');
		expect(authModeLabel('')).toBe('Not reported');
		expect(authModeLabel('custom_sso')).toBe('custom_sso');
	});

	it('sorts A–Z by name without changing the input', () => {
		const c = (id: string, displayName: string): ConnectionDisplay => ({
			id,
			revision: 1,
			slug: id,
			displayName,
			provider: 'claude',
			providerType: 'anthropic',
			authMode: 'subscription_cli',
			enabled: true,
			archived: false,
			maxConcurrentTurns: 1,
			offices: [],
			discoveredModelCount: 0
		});
		const input = [c('2', 'Zed'), c('1', 'Alpha')];
		expect(sortConnections(input).map((x) => x.id)).toEqual(['1', '2']);
		expect(input[0].id).toBe('2');
	});
});
