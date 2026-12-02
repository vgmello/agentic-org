import { untrack } from 'svelte';
import type { OfficeInfo, OrgSnapshot, ProjectTeam, WorkItemSummary } from '$lib/proto';
import { inboxApi } from '$lib/modules/inbox/api';
import { OpenInboxFence, withoutOpenInbox } from '$lib/modules/inbox/open-inbox-fence';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import { earliestPositions, type FeedPositions } from '$lib/platform/http/event-cursor';
import { openLive } from '$lib/platform/workspace/live-subscription';
import type { InboxItem } from '$lib/platform/workspace/inbox-types';
import {
	mergeProjectHealthOverlayMap,
	stripVolatileOverlayMap,
	type ProjectHealthOverlay,
	type ProjectHealthOverlayUpdateOptions
} from '$lib/platform/workspace/project-health';
import {
	setShellDataContext,
	useShellData,
	type ShellDataContext,
	type ShellRefreshResult
} from '$lib/platform/workspace/shell-data-context';
import { orgApi } from '$lib/modules/organization/api';
import { owner } from '$lib/modules/organization/model';
import { needsYou } from '$lib/modules/work/saved';
import { loadShellWorkItems } from '$lib/modules/workitems/shell-summary';

export { loadShellWorkItems, useShellData, type ShellRefreshResult };

export interface ShellDataOptions {
	getOrganizationId: () => string;
	getBaseOffices: () => OfficeInfo[];
	loadOffices: (
		organizationId: string,
		baseOffices: OfficeInfo[],
		signal?: AbortSignal
	) => Promise<OfficeInfo[]>;
}

export class ShellData implements ShellDataContext {
	readonly #options: ShellDataOptions;

	snapshot = $state.raw<OrgSnapshot | undefined>(undefined);
	workItems = $state.raw<WorkItemSummary[]>([]);
	workError = $state.raw<unknown>(undefined);
	workErrorSeq = $state(0);
	inboxItems = $state.raw<InboxItem[]>([]);
	inboxLoadedOrganizationId = $state<string | undefined>(undefined);
	#layeredOffices = $state.raw<OfficeInfo[]>([]);
	#rawProjectHealthById = $state.raw<Readonly<Record<string, ProjectHealthOverlay>>>({});
	loaded = $state(false);
	loadedOrganizationId = $state<string | undefined>(undefined);

	#loadSeq = 0;
	readonly #openInbox = new OpenInboxFence();
	#volatileOverlayLoadSeq = -1;
	#leaving = false;
	#activeAbort: AbortController | undefined;
	#live: { orgId: string; stop: () => void } | undefined;
	#untrackSession: () => void;
	#latestLoad: { seq: number; orgId: string; promise: Promise<ShellRefreshResult> } | undefined =
		undefined;

	constructor(options: ShellDataOptions) {
		this.#options = options;
		// A new session (reauth, cross-tab recovery) leaves the old stream dead: reload and reopen. A pending reauth
		// keeps the same session object, so its repeated publishes do nothing; signing out only stops the stream.
		const signedIn = (state: typeof appSession.state) =>
			state.kind === 'signed-in' && !state.reauth ? state.session : undefined;
		let session = untrack(() => signedIn(appSession.state));
		this.#untrackSession = $effect.root(() => {
			$effect(() => {
				const state = appSession.state;
				untrack(() => {
					const next = signedIn(state);
					if (state.kind === 'signed-out') this.#stopLive();
					if (!next || next === session) return;
					const changed = session !== undefined;
					session = next;
					// Any load started (even one still in flight) must be redone under the new session.
					if (!changed || !this.#latestLoad || this.#leaving) return;
					this.#stopLive();
					void this.refresh();
				});
			});
		});
	}

	get organizationId(): string {
		return this.#options.getOrganizationId();
	}

	readonly ownerId = $derived(this.snapshot ? (owner(this.snapshot)?.id ?? 'owner') : 'owner');

	readonly openInboxCount = $derived(this.inboxItems.filter((i) => i.state === 'open').length);

	readonly needsYouCount = $derived(
		this.openInboxCount > 0 ? this.openInboxCount : needsYou(this.workItems, this.ownerId)
	);

	get offices(): OfficeInfo[] {
		return this.#layeredOffices.length > 0 ? this.#layeredOffices : this.#options.getBaseOffices();
	}

	readonly #knownTeamLookup = $derived.by((): Readonly<Record<string, true>> | undefined => {
		const snap = this.snapshot;
		if (!snap) return undefined;
		const lookup: Record<string, true> = {};
		for (const team of snap.teams) lookup[team.id] = true;
		return lookup;
	});

	readonly validProjectTeams = $derived.by((): readonly ProjectTeam[] | undefined => {
		const snap = this.snapshot;
		const lookup = this.#knownTeamLookup;
		if (!snap || !lookup) return undefined;
		return (snap.project_teams ?? []).filter((pt) => Boolean(lookup[pt.team_id]));
	});

	readonly projectHealthById = $derived.by((): Readonly<Record<string, ProjectHealthOverlay>> => {
		const raw = this.#rawProjectHealthById;
		const lookup = this.#knownTeamLookup;
		if (!lookup) return raw;
		const filtered: Record<string, ProjectHealthOverlay> = {};
		for (const [id, overlay] of Object.entries(raw)) {
			if (overlay.teamIds === undefined) {
				filtered[id] = overlay;
			} else {
				filtered[id] = Object.freeze({
					...overlay,
					teamIds: Object.freeze(overlay.teamIds.filter((teamId) => Boolean(lookup[teamId])))
				});
			}
		}
		return Object.freeze(filtered);
	});

	personPanelContext() {
		const id = this.organizationId;
		return {
			organizationId: id,
			snapshot: this.snapshot,
			workItems: this.workItems,
			workLoaded: this.loaded && this.loadedOrganizationId === id && this.workError === undefined
		};
	}

	setProjectHealthOverlays(
		organizationId: string,
		overlays: Readonly<Record<string, ProjectHealthOverlay>>,
		options?: ProjectHealthOverlayUpdateOptions
	): void {
		if (this.#leaving || organizationId !== this.organizationId) return;
		this.#volatileOverlayLoadSeq = this.#loadSeq;
		this.#rawProjectHealthById = mergeProjectHealthOverlayMap(
			this.#rawProjectHealthById,
			overlays,
			options
		);
	}

	clearVolatileProjectHealthCounts(organizationId = this.organizationId): void {
		if (this.#leaving || organizationId !== this.organizationId) return;
		this.#volatileOverlayLoadSeq = -1;
		this.#rawProjectHealthById = stripVolatileOverlayMap(this.#rawProjectHealthById);
	}

	#resetFields(): void {
		this.snapshot = undefined;
		this.workItems = [];
		this.workError = undefined;
		this.inboxItems = [];
		this.inboxLoadedOrganizationId = undefined;
		this.#layeredOffices = [];
		this.#rawProjectHealthById = {};
		this.#volatileOverlayLoadSeq = -1;
		this.loaded = false;
		this.loadedOrganizationId = undefined;
	}

	#applyLoadResults(
		id: string,
		seq: number,
		baseOffices: OfficeInfo[],
		settled: [
			PromiseSettledResult<{ snapshot: OrgSnapshot }>,
			PromiseSettledResult<WorkItemSummary[]>,
			PromiseSettledResult<InboxItem[]>,
			PromiseSettledResult<OfficeInfo[]>
		]
	): ShellRefreshResult {
		const [orgRes, workRes, inboxRes, officesRes] = settled;
		if (orgRes.status === 'fulfilled') this.snapshot = orgRes.value.snapshot;
		const workUpdated = workRes.status === 'fulfilled';
		if (workUpdated) {
			this.workItems = workRes.value;
			this.workError = undefined;
			if (seq > this.#volatileOverlayLoadSeq) {
				this.#rawProjectHealthById = stripVolatileOverlayMap(this.#rawProjectHealthById);
				this.#volatileOverlayLoadSeq = -1;
			}
		} else {
			this.workError = workRes.reason;
			this.workErrorSeq += 1;
		}
		const inboxUpdated = inboxRes.status === 'fulfilled';
		if (inboxUpdated) {
			this.inboxItems = this.#openInbox.admit(seq, inboxRes.value);
			this.inboxLoadedOrganizationId = id;
		}
		this.#layeredOffices = officesRes.status === 'fulfilled' ? officesRes.value : baseOffices;
		this.loadedOrganizationId = id;
		this.loaded = true;
		return { inboxUpdated, workUpdated };
	}

	/**
	 * Opens the organization's Inbox subscription after its first settled load, from the earliest position that load's
	 * data covers: the org view and the Inbox read run in parallel, and either may be older. Cursorless after a failure.
	 */
	#listen(
		id: string,
		view: PromiseSettledResult<{ snapshot: OrgSnapshot }>,
		inbox?: FeedPositions
	) {
		if (this.#live?.orgId === id) return;
		const org = view.status === 'fulfilled' ? view.value.snapshot.position : undefined;
		const positions = inbox && earliestPositions(inbox, { org, messaging: inbox.messaging });
		const stop = openLive((signal) =>
			inboxApi.subscribe(id, positions, () => {
				if (!signal.aborted && !this.#leaving) void this.refresh();
			})
		);
		this.#live = { orgId: id, stop };
	}

	#stopLive(): void {
		this.#live?.stop();
		this.#live = undefined;
	}

	#awaitSuperseded(id: string, seq: number): Promise<ShellRefreshResult> {
		const winning = this.#latestLoad;
		if (winning && winning.orgId === id && winning.seq > seq) {
			return winning.promise;
		}
		return Promise.resolve({ inboxUpdated: false, workUpdated: false });
	}

	load(
		id = this.organizationId,
		reset = false
	): { promise: Promise<ShellRefreshResult>; cancel: () => void } {
		this.#activeAbort?.abort();
		const controller = new AbortController();
		this.#activeAbort = controller;
		const seq = ++this.#loadSeq;
		const generation = untrack(() => appSession.sessionGeneration);
		let cancelled = false;
		let inboxPositions: FeedPositions | undefined;
		if (this.#live && this.#live.orgId !== id) this.#stopLive();
		if (reset) this.#resetFields();
		const baseOffices = untrack(() => this.#options.getBaseOffices());
		const promise: Promise<ShellRefreshResult> = Promise.allSettled([
			orgApi.view(id, controller.signal),
			loadShellWorkItems(id, controller.signal),
			inboxApi.list(
				id,
				controller.signal,
				(coverage) => {
					if (
						!coverage?.denied ||
						this.#leaving ||
						id !== this.organizationId ||
						generation !== appSession.sessionGeneration
					) {
						return;
					}
					this.#openInbox.fence(this.#loadSeq);
					this.inboxItems = withoutOpenInbox(this.inboxItems);
				},
				undefined,
				(positions) => (inboxPositions = positions)
			),
			this.#options.loadOffices(id, baseOffices, controller.signal)
		]).then(async (settled): Promise<ShellRefreshResult> => {
			if (this.#activeAbort === controller) this.#activeAbort = undefined;
			if (this.#leaving || cancelled || generation !== appSession.sessionGeneration) {
				return { inboxUpdated: false, workUpdated: false };
			}
			if (controller.signal.aborted || seq !== this.#loadSeq) {
				return await this.#awaitSuperseded(id, seq);
			}
			const result = this.#applyLoadResults(id, seq, baseOffices, settled);
			const inboxRead = settled[2].status === 'fulfilled' ? inboxPositions : undefined;
			this.#listen(id, settled[0], inboxRead);
			return result;
		});
		// Retain #latestLoad until overwritten by a newer load or dispose() so slower superseded loads can read its result.
		this.#latestLoad = { seq, orgId: id, promise };
		return {
			promise,
			cancel: () => {
				cancelled = true;
				controller.abort();
			}
		};
	}

	refresh(): Promise<ShellRefreshResult> {
		return this.load(this.organizationId, false).promise;
	}

	dispose(): void {
		this.#leaving = true;
		this.#untrackSession();
		this.#stopLive();
		this.#activeAbort?.abort();
		this.#activeAbort = undefined;
		this.#latestLoad = undefined;
		this.inboxLoadedOrganizationId = undefined;
	}
}

export function provideShellData(options: ShellDataOptions): ShellData {
	const data = new ShellData(options);
	setShellDataContext(data);
	return data;
}
