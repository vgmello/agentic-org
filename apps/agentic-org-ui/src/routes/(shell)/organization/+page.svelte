<script lang="ts">
	import ErrorState from '$lib/components/ErrorState.svelte';
	import SkeletonRows from '$lib/components/SkeletonRows.svelte';
	import OrganizationOverview from '$lib/modules/organization/features/overview/OrganizationOverview.svelte';
	import { pageTitle } from '$lib/nav';
	import { useShellData } from '$lib/platform/workspace/shell-data-context';

	const shellData = useShellData();
</script>

<svelte:head><title>{pageTitle('Organization overview')}</title></svelte:head>

{#if shellData.snapshot}
	<OrganizationOverview snapshot={shellData.snapshot} offices={shellData.offices} />
{:else if shellData.loaded}
	<ErrorState
		title="Couldn't load the organization"
		onretry={() => void shellData.refresh().catch(() => {})}
	/>
{:else}
	<SkeletonRows label="Loading the organization" />
{/if}
