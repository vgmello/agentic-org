<!--
  @component
  Agent setup's trail and sub-navigation (prototype v6 settings.js): Organization › Settings › Agents › page, then
  underline tabs Agents / Connections / Runtimes with `aria-current="page"` (TabsNav).
-->
<script lang="ts">
	import Breadcrumbs from '$lib/components/Breadcrumbs.svelte';
	import TabsNav, { type Tab } from '$lib/components/TabsNav.svelte';
	import { AGENT_SETUP_URL } from '../../urls';

	let { current }: { current?: 'Connections' | 'Runtimes' } = $props();

	const tabs: Tab[] = [
		{ label: 'Agents', href: AGENT_SETUP_URL },
		{ label: 'Connections', href: `${AGENT_SETUP_URL}/connections` },
		{ label: 'Runtimes', href: `${AGENT_SETUP_URL}/runtimes` }
	];
	const trail = $derived([
		{ label: 'Organization', href: '/organization' },
		{ label: 'Settings', href: '/settings' },
		current ? { label: 'Agents', href: AGENT_SETUP_URL } : { label: 'Agents' },
		...(current ? [{ label: current }] : [])
	]);
</script>

<div class="px-4 pt-4 sm:px-6">
	<Breadcrumbs items={trail} />
	<TabsNav label="Agent setup" {tabs} pageMenu={false} />
</div>
