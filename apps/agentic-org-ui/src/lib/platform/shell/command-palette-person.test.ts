import { describe, expect, it, vi } from 'vitest';
import type { Member, OrgSnapshot } from '$lib/proto';
import { buildPersonEntries, computeCommandEntries } from './command-palette-search';

function member(id: string, name: string, extra: Partial<Member> = {}): Member {
	return { id, name, kind: 'agent', ...extra } as Member;
}

const snapshot = {
	members: [
		member('owner', 'Olive Owner', { kind: 'person', owner: true }),
		member('vera', 'Vera Lindqvist', {
			agent: { messaging_name: 'vera', role: 'designer', title: 'Design lead' }
		} as Partial<Member>),
		member('ines', 'Inês Duarte', {
			agent: { messaging_name: 'ines', role: 'engineer' }
		} as Partial<Member>),
		member('gone', 'Gone Agent', {
			agent: { messaging_name: 'gone', status: 'offboarded' }
		} as Partial<Member>),
		member('hana', 'Hana Human', { kind: 'person' })
	],
	projects: [],
	teams: []
} as unknown as OrgSnapshot;

function run(query: string, onOpenDm = vi.fn(), viewerId?: string) {
	const personEntries = buildPersonEntries(snapshot, onOpenDm, viewerId);
	const result = computeCommandEntries({
		query,
		isChat: false,
		modalOpen: true,
		channelEntries: [],
		personEntries,
		baseList: [
			{ id: 'go-home', group: 'Navigate', tag: 'Page', icon: 'house', label: 'Home', sub: '' }
		],
		dynamicEntries: [],
		onOpenModalWithQuery: () => {},
		onAskTess: () => {}
	});
	return { result, onOpenDm };
}

describe('command palette @ lookup', () => {
	it('leaves the viewer out of the list', () => {
		expect(run('@', vi.fn(), 'ines').result.map((e) => e.id)).toEqual([
			'dm-owner',
			'dm-vera',
			'dm-hana'
		]);
	});

	it('includes the owner for a plain member and leaves the viewer out', () => {
		const ids = run('@', vi.fn(), 'ines').result.map((e) => e.id);
		expect(ids).toContain('dm-owner');
		expect(ids).not.toContain('dm-ines');
	});

	it('leaves the owner out of the owner’s own list', () => {
		const ids = run('@', vi.fn(), 'owner').result.map((e) => e.id);
		expect(ids).not.toContain('dm-owner');
		expect(ids).toContain('dm-ines');
	});

	it('lists every current member but former agents for a bare @', () => {
		expect(run('@').result.map((e) => e.label)).toEqual([
			'Olive Owner',
			'Vera Lindqvist',
			'Inês Duarte',
			'Hana Human'
		]);
	});

	it('filters by name, handle, role and title, ignoring case and accents', () => {
		expect(run('@vera l').result.map((e) => e.id)).toEqual(['dm-vera']);
		expect(run('@VERA').result.map((e) => e.id)).toEqual(['dm-vera']);
		expect(run('@ines').result.map((e) => e.id)).toEqual(['dm-ines']);
		expect(run('@designer').result.map((e) => e.id)).toEqual(['dm-vera']);
		expect(run('@nobody').result).toEqual([]);
	});

	it('does not match on group or tag words', () => {
		expect(run('@agent').result).toEqual([]);
	});

	it('opens the DM for the chosen member and never uses an href', () => {
		const { result, onOpenDm } = run('@vera');
		expect(result[0].href).toBeUndefined();
		result[0].action?.();
		expect(onOpenDm).toHaveBeenCalledWith('vera');
	});

	it('leaves normal search unchanged and omits the Ask Tess fallback in @ mode', () => {
		expect(run('home').result.map((e) => e.id)).toEqual(['go-home', 'ask-tess-fallback']);
		expect(run('@').result.some((e) => e.id === 'ask-tess-fallback')).toBe(false);
	});

	it('returns no person rows without a snapshot', () => {
		expect(buildPersonEntries(undefined, () => {})).toEqual([]);
	});
});
