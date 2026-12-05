import { appSession } from '$lib/platform/auth/app-session.svelte';
import { unavailableCall } from '$lib/platform/unavailable-api';
import { orgApi } from './api';
import { createAgentLifecycle, type AgentLifecycleApi } from './agent-lifecycle';

function signedIn() {
	return appSession.state.kind === 'signed-in';
}

const gateway = createAgentLifecycle({
	http: { submit: (path, body, signal) => appSession.controller().submit(path, body, signal) },
	orgApi
});

/** The browser gateway's agent Pause/Resume, Offboard and Edit. Fails closed without a signed-in session. */
export const agentLifecycle: AgentLifecycleApi = Object.freeze<AgentLifecycleApi>({
	setPaused: (organizationId, memberId, paused, seenVersion) =>
		signedIn()
			? gateway.setPaused(organizationId, memberId, paused, seenVersion)
			: unavailableCall(),
	offboard: (organizationId, memberId, seenVersion) =>
		signedIn() ? gateway.offboard(organizationId, memberId, seenVersion) : unavailableCall(),
	update: (organizationId, memberId, change, seenVersion) =>
		signedIn() ? gateway.update(organizationId, memberId, change, seenVersion) : unavailableCall()
});
