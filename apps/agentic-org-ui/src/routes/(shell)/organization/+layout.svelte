<script lang="ts">
	// The Organization header and its views (prototype v6 pages/organization.js). Only Overview is built so far.
	import PageHeader from '$lib/components/PageHeader.svelte';
	import TabsNav from '$lib/components/TabsNav.svelte';

	let { data, children } = $props();
</script>

<div class="section-header org-directory-header">
	<PageHeader title={data.connection.organization.name} description="Organization" />
	<TabsNav
		label="Organization views"
		tabs={[{ label: 'Overview', href: '/organization' }]}
		focusHeading
	/>
</div>
{@render children()}
