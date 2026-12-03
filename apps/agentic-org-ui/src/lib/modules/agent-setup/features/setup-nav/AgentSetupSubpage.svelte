<!--
  @component
  One Agent setup sub-page (Connections or Runtimes) with its own `AgentSetupController`: mounted once the session has booted, remounted
  when the organization changes, disposed on destroy.
-->
<script lang="ts">
	import { onDestroy } from 'svelte';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import { AgentSetupController } from '../../agent-setup.svelte';
	import ConnectionsPage from '../connections/ConnectionsPage.svelte';
	import RuntimesPage from '../runtimes/RuntimesPage.svelte';
	import AgentSetupNav from './AgentSetupNav.svelte';

	let { page, organizationId }: { page: 'Connections' | 'Runtimes'; organizationId: string } =
		$props();

	// Reads before the session finishes booting fail with "Sign in required" on a direct load.
	const booting = $derived(appSession.state.kind === 'loading');
	const controller = new AgentSetupController({ organizationId: () => organizationId });
	onDestroy(() => controller.dispose());
</script>

<AgentSetupNav current={page} />
{#if booting}
	<!-- The page mounts once the session is known. -->
{:else}
	<!-- A new organization remounts the page, whose onMount `sync()` reloads. -->
	{#key organizationId}
		{#if page === 'Connections'}
			<ConnectionsPage {controller} {organizationId} />
		{:else}
			<RuntimesPage {controller} />
		{/if}
	{/key}
{/if}
