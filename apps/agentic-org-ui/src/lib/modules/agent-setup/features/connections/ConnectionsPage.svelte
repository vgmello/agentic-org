<!--
  @component
  Organization settings › Agent setup › Provider connections (T-A328 slice P5). The route supplies the shared
  `AgentSetupController` (it also feeds the runtimes page) and the organization id; this loads it, shows the list
  and, for the owner, opens the Add connection wizard. Add shows only to the organization owner: the server's rule is
  `require_owner` ("only the organization owner can manage provider connections and pools",
  crates/org-office/src/office/providers.rs), and `CreateProviderConnection` is "Owner creates" in
  crates/org-office/src/organization/features/agent_lifecycle.rs. UI honesty only: the server enforces.
-->
<script lang="ts">
	import { onMount } from 'svelte';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import { viewerAccess } from '$lib/platform/auth/viewer-role';
	import { maybeShellData } from '$lib/platform/workspace/shell-data-context';
	import type { AgentSetupController } from '../../agent-setup.svelte';
	import { ConnectionEditor } from '../../connection-editor.svelte';
	import type { ConnectionDisplay } from '../../connections-present';
	import { ProviderWizard } from '../../provider-wizard.svelte';
	import AddConnectionDialog from './AddConnectionDialog.svelte';
	import ConnectionsView from './ConnectionsView.svelte';
	import EditConnectionDialog from './EditConnectionDialog.svelte';

	let { controller, organizationId }: { controller: AgentSetupController; organizationId: string } =
		$props();

	const shellData = maybeShellData();
	const mayCreate = $derived(
		viewerAccess(appSession.state, organizationId, shellData?.snapshot).owner
	);

	// Loads on first show, and again if the organization changed since the controller last loaded.
	onMount(() => controller.sync());

	let adding = $state(false);
	/** A new wizard for each opening (the dialog disposes it on close), so a closed dialog never keeps half-typed values or a stale idempotency key. */
	let opening = $state(0);
	let wizard = $state.raw<ProviderWizard | undefined>();

	let editing = $state(false);
	let editOpening = $state(0);
	let editor = $state.raw<ConnectionEditor | undefined>();

	function openWizard() {
		wizard = new ProviderWizard(() => organizationId);
		opening++;
		adding = true;
	}

	function openEditor(connection: ConnectionDisplay) {
		editor = new ConnectionEditor(() => organizationId, connection);
		editOpening++;
		editing = true;
	}

	function headingFallback(): HTMLElement | null {
		return typeof document === 'undefined' ? null : document.getElementById('connections-heading');
	}
</script>

<ConnectionsView
	state={controller.state}
	connections={controller.connections}
	{mayCreate}
	includeArchived={controller.includeArchived}
	onadd={openWizard}
	onretry={() => controller.reload()}
	onselect={openEditor}
	ontogglearchived={(next) => controller.setIncludeArchived(next)}
/>

{#if mayCreate && wizard}
	{#key opening}
		<AddConnectionDialog bind:open={adding} {wizard} oncreated={() => controller.reload()} />
	{/key}
{/if}

{#if editor}
	{#key editOpening}
		<EditConnectionDialog
			bind:open={editing}
			{editor}
			mayManage={mayCreate}
			onupdated={() => controller.reload()}
			onreload={() => controller.reload()}
			fallback={headingFallback}
		/>
	{/key}
{/if}
