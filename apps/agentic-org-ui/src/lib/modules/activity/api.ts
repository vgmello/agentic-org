import { appSession } from '$lib/platform/auth/app-session.svelte';
import { unavailableCall } from '$lib/platform/unavailable-api';
import type { OpenMailboxCoverage } from '$lib/modules/inbox';
import { inboxApi } from '$lib/modules/inbox/api';
import { orgApi } from '$lib/modules/organization/api';
import { workItemsApi } from '$lib/modules/workitems/api';
import { resumeFeeds, type FeedPositions } from '$lib/platform/http/event-cursor';
import { createHttpActivityApi } from './http-api';
import type {
	ActivityChatAccess,
	ActivityOptions,
	ActivityPage,
	ActivityQuery,
	ActivityThread,
	ActivityThreadTarget
} from './types';

/** The merged, authorized Activity feed (our-org-in-the-app §6, §6.1). */
export interface ActivityApi {
	/** Matching rows newest first. Access observations arrive while other reads are pending. */
	feed(
		organizationId: string,
		query: ActivityQuery,
		limit: number,
		signal?: AbortSignal,
		onOpenMailboxDenied?: (coverage: OpenMailboxCoverage) => void,
		onChatAccess?: (observation: ActivityChatAccess) => void
	): Promise<ActivityPage>;
	/** The teams, members and projects the filters offer. */
	options(organizationId: string): Promise<ActivityOptions>;
	/** One authorized thread, read-only unless the owner is a participant. */
	thread(
		organizationId: string,
		target: ActivityThreadTarget,
		signal?: AbortSignal,
		cursor?: number,
		onConversationDenied?: () => void
	): Promise<ActivityThread>;
	/** Office chat and organization invalidations, even when no new Activity row arrives. */
	onThreadInvalidated(organizationId: string, onInvalidated: () => void): () => void;
	/** Invalidation for a scoped refresh through the same feed path as an initial read. */
	subscribe(
		organizationId: string,
		positions: FeedPositions | undefined,
		onChange: () => void,
		signal?: AbortSignal
	): Promise<() => void>;
}

function signedInSession() {
	return appSession.state.kind === 'signed-in' ? appSession.state.session : undefined;
}

function subscribeActivityFeeds(
	organizationId: string,
	positions: FeedPositions | undefined,
	onEvent: (invalidatesChat: boolean) => void
): () => void {
	const session = signedInSession();
	if (!session) return () => {};
	const orgScope = {
		kind: 'organization' as const,
		instance_id: session.instance_id,
		org_id: organizationId
	};
	const officeId = session.organizations.find((o) => o.org_id === organizationId)?.office_ids[0];
	const subscriptions = [
		...resumeFeeds(orgScope, positions),
		...(officeId
			? ([
					{
						scope: {
							kind: 'office' as const,
							instance_id: session.instance_id,
							org_id: organizationId,
							office_id: officeId
						},
						feed: 'work' as const
					},
					{
						scope: {
							kind: 'office' as const,
							instance_id: session.instance_id,
							org_id: organizationId,
							office_id: officeId
						},
						feed: 'presence' as const
					}
				] as const)
			: [])
	];
	return appSession.controller().subscribeEvents(subscriptions, {
		onChange: ({ feed }) => onEvent(feed === 'messaging' || feed === 'organization'),
		onResync: ({ feed }) => onEvent(feed === 'messaging' || feed === 'organization')
	});
}

const gatewayActivityApi = createHttpActivityApi({
	http: {
		read: (path, signal, options) => appSession.controller().read(path, signal, options),
		submit: (path, body, signal, options) =>
			appSession.controller().submit(path, body, signal, options)
	},
	orgApi,
	workItemsApi,
	inboxApi,
	sessionGeneration: () => appSession.sessionGeneration,
	viewerId: (organizationId) =>
		signedInSession()?.organizations.find((o) => o.org_id === organizationId)?.employee_id,
	subscribe: subscribeActivityFeeds
});

// Production routes through the signed-in browser gateway and fails closed when signed out.
// Under `bun run dev:mock`, `e2e/fakes/modules/activity.ts` stands in for this file.
export const activityApi: ActivityApi = Object.freeze<ActivityApi>({
	feed: (organizationId, query, limit, signal, onOpenMailboxDenied, onChatAccess) =>
		signedInSession()
			? gatewayActivityApi.feed(
					organizationId,
					query,
					limit,
					signal,
					onOpenMailboxDenied,
					onChatAccess
				)
			: unavailableCall(),
	options: (organizationId) =>
		signedInSession() ? gatewayActivityApi.options(organizationId) : unavailableCall(),
	thread: (organizationId, target, signal, cursor, onConversationDenied) =>
		signedInSession()
			? gatewayActivityApi.thread(organizationId, target, signal, cursor, onConversationDenied)
			: unavailableCall(),
	onThreadInvalidated: (organizationId, onInvalidated) =>
		gatewayActivityApi.onThreadInvalidated(organizationId, onInvalidated),
	subscribe: (...args) =>
		signedInSession() ? gatewayActivityApi.subscribe(...args) : unavailableCall()
});
