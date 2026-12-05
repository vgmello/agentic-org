<script lang="ts">
	import { page } from '$app/state';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import { canReadSessionLog } from '$lib/modules/members/features/session-log/access';
	import PageHeader from '$lib/components/PageHeader.svelte';
	import SessionLogView from '$lib/modules/members/features/session-log/SessionLogView.svelte';

	let { data } = $props();
</script>

{#if canReadSessionLog(appSession.state, data.connection.organization.id, data.snapshot)}
	{#key JSON.stringify( [appSession.sessionGeneration, data.connection.organization.id, page.params.memberId, page.params.runId] )}
		<SessionLogView
			organizationId={data.connection.organization.id}
			memberId={page.params.memberId ?? ''}
			memberName={data.memberName}
			runId={page.params.runId ?? ''}
		/>
	{/key}
{:else}
	<PageHeader
		title="Session log"
		back={{
			href: `/members/${encodeURIComponent(page.params.memberId ?? '')}/runs`,
			label: 'Runs'
		}}
	/>
	<p class="p-4 text-fg-secondary" role="status">
		{appSession.state.kind === 'loading'
			? 'Checking access…'
			: 'Only owners can read session logs.'}
	</p>
{/if}
