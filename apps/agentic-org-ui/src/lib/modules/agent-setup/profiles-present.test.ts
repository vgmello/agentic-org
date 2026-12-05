import { describe, expect, it } from 'vitest';
import type { WireConnection, WireProfile } from './http-wire';
import { presentProfiles } from './profiles-present';
import type { WireBinding } from './setup-readers';

const conn = (id: string, name: string, over: Partial<WireConnection> = {}): WireConnection => ({
	id,
	revision: 1,
	key: id,
	name,
	providerType: 'anthropic',
	authMode: 'subscription_cli',
	runtimeDriver: 'claude',
	enabled: true,
	archived: false,
	maxConcurrentTurns: 1,
	...over
});
const connections = [conn('c-a', 'Alpha'), conn('c-b', 'Bravo'), conn('c-z', 'Zulu')];
const ready = (connectionId: string): WireBinding => ({
	officeId: 'off-1',
	connectionId,
	status: 'ready',
	modelIds: []
});
const profile = (connectionIds: string[]): WireProfile => ({
	id: 'p1',
	name: 'Default',
	connectionIds,
	archived: false
});

describe('presentProfiles', () => {
	it('keeps the server fallback order instead of sorting by name', () => {
		const [p] = presentProfiles([profile(['c-z', 'c-a'])], connections, []);
		expect(p!.connections.map((c) => c.displayName)).toEqual(['Zulu', 'Alpha']);
	});

	it('counts only ready connections', () => {
		const bindings: WireBinding[] = [
			ready('c-z'),
			{ officeId: 'off-1', connectionId: 'c-a', status: 'auth_expired', modelIds: [] }
		];
		const [p] = presentProfiles([profile(['c-z', 'c-a'])], connections, bindings);
		expect(p!.readyCount).toBe(1);
		expect(p!.connections.map((c) => c.ready)).toEqual([true, false]);
	});

	it('does not count stale readiness', () => {
		const stale = { ...ready('c-a'), stale: true };
		const [p] = presentProfiles([profile(['c-a'])], connections, [stale]);
		expect(p!.readyCount).toBe(0);
	});

	it('flags a missing connection in place and never counts it ready', () => {
		const [p] = presentProfiles([profile(['c-b', 'gone', 'c-a'])], connections, [
			ready('gone'),
			ready('c-a')
		]);
		expect(p!.connections.map((c) => [c.id, c.known])).toEqual([
			['c-b', true],
			['gone', false],
			['c-a', true]
		]);
		expect(p!.readyCount).toBe(1);
	});

	it('carries the profile models, or null when not loaded', () => {
		const models = [{ id: 'm1', supporting: 2, ready: 1, stale: false }];
		const [p] = presentProfiles([profile([])], connections, [], { p1: models });
		expect(p!.models).toEqual(models);
		expect(presentProfiles([profile([])], connections, [])[0]!.models).toBeNull();
	});

	it('never counts an archived connection as ready', () => {
		const archived = conn('c-old', 'Old', { archived: true, enabled: false });
		const [p] = presentProfiles([profile(['c-old'])], [archived], [ready('c-old')]);
		expect(p!.readyCount).toBe(0);
		expect(p!.connections[0]!.ready).toBe(false);
	});
});
