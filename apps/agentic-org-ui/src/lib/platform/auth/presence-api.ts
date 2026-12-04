// The office's member presence over the session transport, and the app's one presence store: the presence route lists it, the presence feed's
// `member.presence_changed` events change it. e2e composes a fake in its place (e2e/vite-composition.ts).
import { MemberPresenceStore } from '$lib/platform/workspace/member-presence.svelte';
import {
	decodeExternalMemberSession,
	decodePresence,
	decodePresenceCards
} from '$lib/platform/workspace/presence';
import type { PresenceApi } from '$lib/platform/workspace/member-presence.svelte';
import { appSession } from './app-session.svelte';
import { asNonEmptyStr, asRec } from '$lib/platform/http/decode';
import { unwrapGatewayResult } from '$lib/platform/http/gateway-errors';

export const presenceApi: PresenceApi = {
	async list(organizationId, signal) {
		const path = `/api/v1/organizations/${encodeURIComponent(organizationId)}/presence`;
		const reply = await appSession.controller().read(path, signal);
		return decodePresenceCards(unwrapGatewayResult(reply, 'Presence could not be loaded.').members);
	},
	subscribe(organizationId, on) {
		const s = appSession.state;
		if (s.kind !== 'signed-in') return () => {};
		const scope = {
			kind: 'organization' as const,
			instance_id: s.session.instance_id,
			org_id: organizationId
		};
		return appSession.controller().subscribeEvents([{ scope, feed: 'presence' }], {
			onReady: () => on.relist(),
			onResync: () => on.relist(),
			onChange: (frame) => {
				if (frame.event !== 'member.presence_changed') return;
				const data = asRec(frame.data);
				const id = asNonEmptyStr(data?.member_id);
				if (id)
					on.changed(
						id,
						decodePresence(data?.presence),
						asNonEmptyStr(data?.current_task_id),
						decodeExternalMemberSession(data?.session_mode, data?.external_session)
					);
			}
		});
	},
	onSessionEnded: (listener) => appSession.onSessionEnded(() => listener())
};

export const memberPresence = new MemberPresenceStore(presenceApi);
