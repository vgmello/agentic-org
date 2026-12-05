import { createContext } from 'svelte';
import type { OfficeInfo, OrgSnapshot, ProjectTeam, WorkItemSummary } from '$lib/proto';
import type { InboxItem } from './inbox-types';
import type { ProjectHealthOverlay, ProjectHealthOverlayUpdateOptions } from './project-health';

export interface ShellRefreshResult {
	inboxUpdated: boolean;
	workUpdated: boolean;
}

export interface ShellDataContext {
	readonly organizationId: string;
	readonly snapshot: OrgSnapshot | undefined;
	readonly workItems: WorkItemSummary[];
	readonly workError: unknown;
	readonly workErrorSeq: number;
	readonly inboxItems: InboxItem[];
	readonly inboxLoadedOrganizationId: string | undefined;
	readonly loaded: boolean;
	readonly loadedOrganizationId: string | undefined;
	readonly ownerId: string;
	readonly openInboxCount: number;
	readonly needsYouCount: number;
	readonly offices: OfficeInfo[];
	readonly validProjectTeams: readonly ProjectTeam[] | undefined;
	readonly projectHealthById: Readonly<Record<string, ProjectHealthOverlay>>;
	setProjectHealthOverlays(
		organizationId: string,
		overlays: Readonly<Record<string, ProjectHealthOverlay>>,
		options?: ProjectHealthOverlayUpdateOptions
	): void;
	clearVolatileProjectHealthCounts(organizationId?: string): void;
	load(id?: string, reset?: boolean): { promise: Promise<ShellRefreshResult>; cancel: () => void };
	refresh(): Promise<ShellRefreshResult>;
	dispose(): void;
}

const [getShellDataContext, setShellDataContext] = createContext<ShellDataContext>();

export { setShellDataContext };

export function useShellData(): ShellDataContext {
	return getShellDataContext();
}

/** The shell data, or undefined where no shell layout provides it (the context getter throws there). */
export function maybeShellData(): ShellDataContext | undefined {
	try {
		return getShellDataContext();
	} catch {
		return undefined;
	}
}
