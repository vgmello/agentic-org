<script lang="ts">
	// Organization settings › Costs: the route composes the costs module with the viewer's time zone and the member
	// profile's Cost tab, where an agent's budgets are set; the module itself depends on neither.
	import { pageTitle } from '$lib/nav';
	import CostsSettingsPage from '$lib/modules/costs/features/settings-page/CostsSettingsPage.svelte';
	import { tabHref } from '$lib/modules/members';
	import { owner } from '$lib/modules/organization/model';
	import { accountZone } from '$lib/modules/preferences';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import { viewerAccess } from '$lib/platform/auth/viewer-role';
	import { useShellData } from '$lib/platform/workspace/shell-data-context';

	let { data } = $props();
	const shellData = useShellData();
	const organizationId = $derived(data.connection.organization.id);
	const viewerIsOwner = $derived(
		appSession.state.kind === 'signed-in' && shellData.snapshot && owner(shellData.snapshot)
			? viewerAccess(appSession.state, organizationId, shellData.snapshot).owner
			: undefined
	);
	$effect(() => void accountZone.ensure(organizationId));
</script>

<svelte:head><title>{pageTitle('Costs', 'Organization settings')}</title></svelte:head>

{#if accountZone.loaded}
	{#key `${organizationId}|${accountZone.zone}`}<CostsSettingsPage
			{organizationId}
			zone={accountZone.zone}
			{viewerIsOwner}
			memberHref={(memberId) => tabHref(memberId, 'cost')}
		/>{/key}
{/if}
