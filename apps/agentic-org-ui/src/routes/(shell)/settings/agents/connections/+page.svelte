<script lang="ts">
	import { pageTitle } from '$lib/nav';
	import { AgentSetupSubpage } from '$lib/modules/agent-setup/ui';

	let { data } = $props();
</script>

<svelte:head><title>{pageTitle('Connections', 'Organization settings')}</title></svelte:head>

<AgentSetupSubpage page="Connections" organizationId={data.connection.organization.id} />
