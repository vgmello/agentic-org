import { describe, expect, it } from 'vitest';
import type { OfficeInfo, OfficeStatusReason } from '$lib/proto';
import { sampleOrg } from '$lib/modules/organization/sample';
import {
	agentsIn,
	applyStatusUpdate,
	copyDetails,
	displayStatus,
	displayStatusFor,
	isHere,
	orderOffices,
	roleInfo,
	rowLabel,
	repairLocation,
	sampleRestartDeadlines,
	secondaryText,
	statusIcon,
	statusInfo,
	unplacedAgents,
	restartAction,
	restartOutcome,
	whyForLabel,
	whyStopped
} from './model';

const office = (id: string, name: string, over: Partial<OfficeInfo> = {}): OfficeInfo => ({
	id,
	organization_id: 'org',
	name,
	role: 'satellite',
	host: 'This computer',
	status: 'active',
	...over
});
const hq = office('hq', 'Main office', { role: 'hq' });

describe('OFC-1 the list order and what each row says', () => {
	it('HQ, this computer’s offices, other offices A–Z, then invitations', () => {
		const list = orderOffices([
			office('i', 'Laptop', { status: 'pending', host: 'laptop.local' }),
			office('b', 'Build box', { host: 'build.local', status: 'offline' }),
			office('l2', 'Office 2'),
			hq,
			office('s', 'Studio Mac', { host: '192.168.1.31' }),
			office('l1', 'Aardvark'),
			office('b2', 'Zeta box', { host: 'z.local' })
		]);
		expect(list.map((o) => o.name)).toEqual([
			'Main office',
			'Aardvark',
			'Office 2',
			'Build box',
			'Studio Mac',
			'Zeta box',
			'Laptop'
		]);
	});

	it('every status has its word and a tone, and an unknown one is never read as healthy', () => {
		expect(statusInfo('active')).toEqual({ label: 'Online', tone: 'ok' });
		expect(statusInfo('unavailable').label).toBe('Stopped');
		expect(statusInfo('update_needed').tone).toBe('warn');
		expect(statusInfo('pending').label).toBe('Invited');
		expect(statusInfo(undefined)).toEqual({ label: 'Status unknown', tone: 'muted' });
		expect(statusInfo('unknown').tone).not.toBe('ok');
	});

	it('the line under a name: This computer, invitation, or where it is', () => {
		expect(secondaryText(hq)).toBe('This computer');
		expect(secondaryText(office('i', 'I', { host: 'i.local', status: 'pending' }))).toBe(
			'invitation'
		);
		expect(secondaryText(office('s', 'S', { host: '192.168.1.31' }))).toBe('192.168.1.31');
		expect(isHere(hq)).toBe(true);
		expect(isHere(office('e', 'E', { host: 'studio.local', endpoint: 'unix:///tmp/o.sock' }))).toBe(
			true
		); // structural: it has a local endpoint
		expect(isHere(office('s', 'S', { host: '192.168.1.31' }))).toBe(false);
	});

	it('an unrecognised role is never described as HQ or as an office that keeps a copy', () => {
		expect(roleInfo(hq).label).toBe('HQ');
		expect(roleInfo(office('s', 'S')).label).toBe('Office');
		for (const role of ['unknown', undefined] as const) {
			const info = roleInfo(office('x', 'X', { role }));
			expect(info.label).toBe('Unknown');
			expect(info.description).not.toMatch(/keeps/);
		}
	});

	it('the other statuses have their words too', () => {
		expect(statusInfo('starting').label).toBe('Starting');
		expect(statusInfo('offline')).toEqual({ label: 'Offline', tone: 'muted' });
	});

	it('counts the agents placed in an office; people are never placed', () => {
		const s = sampleOrg('office-1');
		expect(agentsIn(s, 'office-1').length).toBe(7);
		expect(agentsIn(s, 'office-1').some((m) => m.kind !== 'agent')).toBe(false);
		expect(agentsIn(s, 'nowhere')).toEqual([]);
	});

	it('agents whose office is gone, or who have none, are unplaced', () => {
		const s = sampleOrg('office-1');
		expect(unplacedAgents(s, [office('office-1', 'HQ', { role: 'hq' })]).map((m) => m.id)).toEqual([
			'ines'
		]);
		expect(unplacedAgents(s, []).length).toBe(8);
	});
});

describe('agents who have left are not in an office', () => {
	it('are not counted in an office nor listed as unplaced', () => {
		const s = sampleOrg('office-1');
		const left = {
			...s,
			members: s.members.map((m) =>
				m.id === 'sam' ? { ...m, agent: { ...m.agent!, status: 'offboarded' as const } } : m
			)
		};
		expect(agentsIn(s, 'office-1').length).toBe(7);
		expect(agentsIn(left, 'office-1').map((m) => m.id)).not.toContain('sam');
		expect(agentsIn(left, 'office-1').length).toBe(6);
		expect(unplacedAgents(left, []).map((m) => m.id)).not.toContain('sam'); // the office is gone, he is not "unplaced" either
	});
});

describe('OFC-13 each status has its icon, and a row says everything to a screen reader', () => {
	it('gives every status its own icon from the spec, and an unknown one a question mark', () => {
		expect(
			(
				[
					'active',
					'starting',
					'offline',
					'unavailable',
					'update_needed',
					'pending',
					'unknown',
					undefined
				] as const
			).map((s) => statusIcon(s))
		).toEqual([
			'circle',
			'loader',
			'circle-outline',
			'circle-x',
			'circle-arrow-up',
			'mail',
			'circle-help',
			'circle-help'
		]);
		expect(statusIcon('unreachable')).toBe('wifi-off');
		expect(statusIcon('checking')).toBe('loader');
	});

	it('the row label has the name, HQ, where it runs, the status and the agents', () => {
		expect(rowLabel(hq, 6, true, 'active')).toBe(
			"Main office, HQ, This computer (you're here), Online, 6 agents, opens details"
		);
		expect(
			rowLabel(
				office('s', 'Studio', { host: '192.168.1.31', status: 'offline' }),
				1,
				false,
				'offline'
			)
		).toBe('Studio, 192.168.1.31, Offline, 1 agent, opens details');
	});

	it('leaves the count out while the agents are still being counted', () => {
		expect(rowLabel(hq, undefined, false, 'active')).toBe(
			'Main office, HQ, This computer, Online, opens details'
		);
	});
});

describe('OFC-12 status is never shown stale', () => {
	it('the connected office is Online only while it is verified, Unreachable when it does not answer, Checking meanwhile', () => {
		expect(displayStatus(true, 'up')).toBe('active');
		// The host answering is not the office being up: another reported status wins over Online.
		expect(displayStatus(true, 'up', 'active')).toBe('active');
		expect(displayStatus(true, 'up', 'unavailable')).toBe('unavailable');
		expect(displayStatus(true, 'up', 'starting')).toBe('starting');
		expect(displayStatus(true, 'down', 'active')).toBe('unreachable');
		expect(displayStatus(true, 'down')).toBe('unreachable');
		expect(displayStatus(true, 'checking')).toBe('checking');
	});

	it('any office the app is not connected to is "Status unknown", whatever was saved', () => {
		for (const check of ['up', 'down', 'checking'] as const)
			expect(statusInfo(displayStatus(false, check))).toEqual({
				label: 'Status unknown',
				tone: 'muted'
			});
	});

	it('the words and tones of the new states', () => {
		expect(statusInfo('unreachable')).toEqual({ label: 'Unreachable', tone: 'bad' });
		expect(statusInfo('checking')).toEqual({ label: 'Checking…', tone: 'info' });
	});

	it('the row label says the verified status, not the saved one', () => {
		expect(rowLabel(hq, 1, true, 'unreachable')).toBe(
			"Main office, HQ, Can't reach this office, Unreachable, 1 agent, opens details"
		);
		expect(rowLabel(hq, 1, false, 'status_unknown')).toBe(
			'Main office, HQ, This computer, Status unknown, 1 agent, opens details'
		);
	});
});

describe('OFC-12 which office is verified', () => {
	it('only the office the app is connected to can be Online; another office with the same saved status reads unknown', () => {
		expect(displayStatusFor('hq', 'hq', 'up')).toBe('active');
		expect(displayStatusFor('office-2', 'hq', 'up')).toBe('status_unknown');
		expect(displayStatusFor('office-2', 'hq', 'down')).toBe('status_unknown');
	});
});

describe('OFC-11..13 why an office stopped', () => {
	const NOW = new Date('2026-11-08T12:00:00.000Z');
	const stopped = (
		status_reason?: OfficeStatusReason,
		next_restart_at?: string,
		status: OfficeInfo['status'] = 'offline'
	) => ({ host: 'hq-machine', status, status_reason, next_restart_at });

	it('gives each reason its words, and "It isn’t running" when the host does not know why', () => {
		expect(whyStopped(stopped('crashed'), NOW)).toBe('It stopped unexpectedly');
		expect(whyStopped(stopped('start_timeout', undefined, 'unavailable'), NOW)).toBe(
			"It didn't start in time"
		);
		expect(whyStopped(stopped('stopped_by_owner', undefined, 'unavailable'), NOW)).toBe(
			'You stopped it'
		);
		expect(whyStopped(stopped(undefined, undefined, 'unavailable'), NOW)).toBe("It isn't running");
	});

	it('ends with the countdown while a restart is pending, and "Trying again" for in_use', () => {
		expect(whyStopped(stopped('crashed', '2026-11-08T12:00:20.000Z'), NOW)).toBe(
			'It stopped unexpectedly. Restarting in 20 s'
		);
		expect(whyStopped(stopped('in_use', '2026-11-08T12:00:07.200Z'), NOW)).toBe(
			'Its data is still in use by another Agentic Org process. Trying again shortly'
		);
		expect(whyStopped(stopped(undefined, '2026-11-08T12:00:05.000Z'), NOW)).toBe(
			"It isn't running. Restarting shortly"
		);
		// A time in the past counts down to 0, never negative; junk is ignored.
		expect(whyStopped(stopped('crashed', '2026-11-08T11:59:00.000Z'), NOW)).toBe(
			'It stopped unexpectedly. Restarting shortly'
		);
		expect(whyStopped(stopped('crashed', 'soon'), NOW)).toBe('It stopped unexpectedly');
	});

	it.each([
		[50_000, 'in 50 s'],
		[49_999, 'in 40 s'],
		[40_000, 'in 40 s'],
		[39_999, 'in 30 s'],
		[10_000, 'in 10 s'],
		[9_999, 'shortly'],
		[0, 'shortly']
	])('rounds a restart %i ms away to the correct ten-second step', (remaining, words) => {
		const deadline = new Date(NOW.getTime() + remaining).toISOString();
		expect(whyStopped(stopped('crashed', deadline), NOW)).toBe(
			`It stopped unexpectedly. Restarting ${words}`
		);
	});

	it('samples a second pending office without changing the first office’s countdown', () => {
		const hq = { id: 'hq', ...stopped('crashed', '2026-11-08T12:00:45.000Z') };
		const branch = { id: 'branch', ...stopped('crashed', '2026-11-08T12:00:57.000Z') };
		const first = sampleRestartDeadlines([hq], new Map(), NOW.getTime());
		const both = sampleRestartDeadlines([hq, branch], first, NOW.getTime() + 2_000);
		expect(whyStopped(hq, new Date(both.get('hq')!.observedAt))).toContain('Restarting in 40 s');
		expect(whyStopped(branch, new Date(both.get('branch')!.observedAt))).toContain(
			'Restarting in 50 s'
		);
	});

	it('has words for every reason, and a reason it does not know reads as unknown', () => {
		const text = (r: string) =>
			whyStopped(stopped(r as OfficeStatusReason, undefined, 'unavailable'), NOW);
		expect(text('restarts_exhausted')).toBe("It kept stopping, so it won't restart on its own");
		expect(text('storage_error')).toBe("It can't read or write its data on this computer");
		expect(text('unsupported_version')).toBe(
			"The release components on hq-machine don't match. Run diagnostics and repair the selected instance there."
		);
		expect(whyStopped({ ...stopped('unsupported_version'), host: 'This computer' }, NOW)).toBe(
			"The release components on This computer don't match. Run diagnostics and repair the selected instance there."
		);
		expect(text('invalid_request')).toBe("It couldn't start because of an internal error");
		expect(text('in_use')).toContain('still in use');
		for (const r of ['unknown', 'from_the_future', 'constructor', 'toString'])
			expect(text(r)).toBe("It stopped for a reason this version doesn't know");
	});

	it('a restart that is due is not announced in 0 s, and a time that is not RFC 3339 is ignored', () => {
		expect(whyStopped(stopped('crashed', '2026-11-08T12:00:00.000Z'), NOW)).toBe(
			'It stopped unexpectedly. Restarting shortly'
		);
		for (const junk of ['5', '1', 'soon', '2026-11-08', ''])
			expect(whyStopped(stopped('crashed', junk), NOW)).toBe('It stopped unexpectedly');
		expect(whyStopped(stopped('crashed', '2026-11-08T14:00:20+02:00'), NOW)).toBe(
			'It stopped unexpectedly. Restarting in 20 s'
		);
	});

	it('the screen-reader line never ticks: a near restart reads "shortly", a later one a clock time', () => {
		expect(whyForLabel(stopped('crashed', '2026-11-08T12:00:20.000Z'), NOW)).toBe(
			'it stopped unexpectedly, restarting shortly'
		);
		expect(
			whyForLabel(
				stopped('crashed', '2026-11-08T12:00:20.000Z'),
				new Date('2026-11-08T12:00:09.000Z')
			)
		).toBe('it stopped unexpectedly, restarting shortly');
		expect(whyForLabel(stopped('crashed', '2026-11-08T12:10:00.000Z'), NOW)).toMatch(
			/^it stopped unexpectedly, restarting at \d\d:\d\d$/
		);
		expect(whyForLabel(stopped('crashed'), NOW)).toBe('it stopped unexpectedly');
		expect(whyForLabel(stopped('crashed', '2026-11-08T11:00:00.000Z'), NOW)).toBe(
			'it stopped unexpectedly, restarting shortly'
		);
	});

	it('a stopped row’s label keeps where it runs and puts the reason after the status', () => {
		const o = office('hq', 'HQ', { role: 'hq', status: 'unavailable' });
		expect(rowLabel(o, 7, true, 'unavailable', 'it stopped unexpectedly, restarting shortly')).toBe(
			"HQ, HQ, This computer (you're here), Stopped: it stopped unexpectedly, restarting shortly, 7 agents, opens details"
		);
	});

	it('an office on this computer never reads Offline: the connected office that the host reports offline is Stopped', () => {
		expect(displayStatus(true, 'up', 'offline')).toBe('unavailable');
		expect(statusInfo(displayStatus(true, 'up', 'offline')).label).toBe('Stopped');
	});

	it('only an office the host reports offline or unavailable has a reason line', () => {
		for (const status of ['active', 'starting', 'pending', 'update_needed'] as const)
			expect(whyStopped(stopped('crashed', undefined, status), NOW)).toBeUndefined();
		expect(whyStopped({ ...stopped('crashed'), status: undefined }, NOW)).toBeUndefined();
	});

	it('copies the office, status, reason, time and app version, never a key', () => {
		const o = {
			id: 'o1',
			organization_id: 'org',
			name: 'HQ',
			host: 'This computer',
			status: 'unavailable',
			status_reason: 'crashed'
		} as OfficeInfo;
		const text = copyDetails(o, 'Stopped', NOW, '0.1.0');
		expect(text).toBe(
			[
				'Office: HQ',
				'Id: o1',
				'Status: Stopped',
				'Reason: crashed',
				'Time: 2026-11-08T12:00:00.000Z',
				'Agentic Org: 0.1.0'
			].join('\n')
		);
		expect(text).not.toMatch(/endpoint|key=|secret/i);
	});
});

describe('OFC-11 what can be done about a stopped office', () => {
	const stoppedFor = (
		status_reason?: OfficeStatusReason,
		status: OfficeInfo['status'] = 'unavailable'
	) => ({ status, status_reason });
	it('names the button by reason: Restart office, Start office after the owner stopped it', () => {
		expect(restartAction(stoppedFor('crashed'))).toEqual({ label: 'Restart office' });
		expect(restartAction(stoppedFor(undefined, 'offline'))).toEqual({ label: 'Restart office' });
		expect(restartAction(stoppedFor('in_use'))).toEqual({ label: 'Restart office' });
		expect(restartAction(stoppedFor('stopped_by_owner'))).toEqual({ label: 'Start office' });
		expect(restartAction(stoppedFor('unknown'))).toEqual({ label: 'Restart office' });
	});
	it('offers none where the contract refuses a restart, or the office is not stopped', () => {
		expect(restartAction(stoppedFor('unsupported_version'))).toEqual({});
		expect(restartAction(stoppedFor('invalid_request'))).toEqual({});
		expect(restartAction({ status: 'active', status_reason: 'crashed' })).toEqual({});
	});
	it('a host that does not list office.restart gets a line instead of a button', () => {
		expect(restartAction(stoppedFor('crashed'), ['office.status_changed'])).toEqual({
			note: 'Update Agentic Org to restart offices from here'
		});
		expect(restartAction(stoppedFor('crashed'), ['office.restart'])).toEqual({
			label: 'Restart office'
		});
		// A reason that can't be restarted still has no button, whatever the host lists.
		expect(restartAction(stoppedFor('unsupported_version'), [])).toEqual({});
	});
	it('reads what office.restart answered', () => {
		expect(restartOutcome('conflict').kind).toBe('wait');
		expect(restartOutcome('unknown_method').kind).toBe('unsupported');
		expect(restartOutcome('not_found').kind).toBe('refresh');
		expect(restartOutcome('unavailable').kind).toBe('refresh');
		expect(restartOutcome('not_authorized').message).toBe(
			"You can't restart this office from here."
		);
		expect(restartOutcome('not_ready').message).toBe(
			'The office host is still starting. Try again in a moment.'
		);
		expect(restartOutcome('weird').kind).toBe('error');
	});
	it('a host that does not list office.status_changed is not live: its connected office reads Status unknown', () => {
		expect(displayStatus(true, 'up', 'active', ['office.status_changed'])).toBe('active');
		expect(displayStatus(true, 'up', 'active', [])).toBe('status_unknown');
		expect(displayStatus(true, 'up', 'unavailable', ['office.restart'])).toBe('status_unknown');
		expect(displayStatus(true, 'up', 'active')).toBe('active'); // capabilities not known yet
		expect(displayStatus(true, 'down', 'active', [])).toBe('unreachable');
	});
});

describe('OFC-11 a live status update from the host', () => {
	const sat = office('sat', 'Second', { status: 'active' });
	const known = [hq, sat];
	it('replaces one office with its updated record and leaves the others as they were', () => {
		const stopped = { ...hq, status: 'unavailable' as const, status_reason: 'crashed' as const };
		expect(applyStatusUpdate(known, 'org', { kind: 'office', office: stopped })).toEqual([
			stopped,
			sat
		]);
	});
	it('adds an office this organization did not have yet, and ignores another organization’s', () => {
		const added = office('new', 'New', { status: 'pending' });
		expect(applyStatusUpdate(known, 'org', { kind: 'office', office: added })).toEqual([
			hq,
			sat,
			added
		]);
		expect(
			applyStatusUpdate(known, 'org', {
				kind: 'office',
				office: { ...added, organization_id: 'other' }
			})
		).toBe(known);
	});
	it('takes the whole list as the truth, keeping only this organization’s offices', () => {
		const stranger = office('x', 'Elsewhere', { organization_id: 'other' });
		expect(applyStatusUpdate(known, 'org', { kind: 'offices', offices: [sat, stranger] })).toEqual([
			sat
		]);
	});
});

describe('BUG-81 BUG-25 machine labels and actionable repair targeting', () => {
	it.each([
		['This computer', undefined, 'This computer'],
		['This computer', '/tmp/test-office.sock', 'This computer'],
		['studio.local', undefined, 'studio.local'],
		['studio.local', '/tmp/test-office.sock', 'This computer (reported as studio.local)']
	])('keeps host %s with endpoint %s identifiable', (host, endpoint, expected) => {
		expect(repairLocation(host, endpoint)).toBe(expected);
		expect(
			whyStopped(
				{ host, endpoint, status: 'unavailable', status_reason: 'unsupported_version' },
				new Date()
			)
		).toBe(
			`The release components on ${expected} don't match. Run diagnostics and repair the selected instance there.`
		);
	});
});
