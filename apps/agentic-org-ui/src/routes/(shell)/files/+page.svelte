<script lang="ts">
	import PageHeader from '$lib/components/PageHeader.svelte';
	import FilesWorkspace from '$lib/modules/files/features/workspace/FilesWorkspace.svelte';
	import { pageTitle } from '$lib/nav';
	import { appSession } from '$lib/platform/auth/app-session.svelte';

	let { data } = $props();
	const organizationId = $derived(data.connection.organization.id);
</script>

<svelte:head><title>{pageTitle('My Private Files')}</title></svelte:head>
<PageHeader title="My Private Files" description="Files only you can access." />
<div class="flex flex-col gap-4 px-4 py-6 sm:px-6 lg:px-8">
	{#key `${organizationId}:${appSession.sessionGeneration}`}
		<FilesWorkspace {organizationId} />
	{/key}
</div>
