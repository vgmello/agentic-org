<script lang="ts">
	import { pageTitle } from '$lib/nav';
	import { AgentSetupSubpage } from '$lib/modules/agent-setup/ui';

	let { data } = $props();
</script>

<svelte:head><title>{pageTitle('Runtimes', 'Organization settings')}</title></svelte:head>

<AgentSetupSubpage page="Runtimes" organizationId={data.connection.organization.id} />
