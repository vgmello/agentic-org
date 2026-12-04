<script lang="ts">
	import PageHeader from '$lib/components/PageHeader.svelte';
	import LocalDomainPanel from '$lib/modules/settings/features/domains/LocalDomainPanel.svelte';
	import { pageTitle } from '$lib/nav';
</script>

<svelte:head><title>{pageTitle('Domains', 'Organization settings')}</title></svelte:head>

<PageHeader
	title="Domains"
	description="Trusted local HTTPS address and shared machine router for this HQ instance."
/>

<div class="px-4 py-6 min-[640px]:px-6 min-[1024px]:px-8">
	<LocalDomainPanel />
</div>
