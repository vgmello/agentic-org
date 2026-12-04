<script lang="ts">
	import { onMount } from 'svelte';
	import { afterNavigate } from '$app/navigation';
	import type { OrgSnapshot } from '$lib/proto';
	import type RemoteMemberTooltipType from './RemoteMemberTooltip.svelte';
	import { attachRemoteTipBootstrap, type RemoteTipTrigger } from './remote-tip-bootstrap';

	let {
		organizationId,
		snapshot,
		routeKey
	}: {
		organizationId: string;
		snapshot?: OrgSnapshot;
		routeKey?: string;
	} = $props();

	let TooltipComp = $state.raw<typeof RemoteMemberTooltipType | undefined>(undefined);
	let tooltipRef = $state<ReturnType<typeof RemoteMemberTooltipType> | undefined>(undefined);
	let initialTrigger = $state.raw<RemoteTipTrigger | null>(null);
	let resetBootstrapKeyboard: (() => void) | undefined;

	afterNavigate(() => {
		initialTrigger = null;
		resetBootstrapKeyboard?.();
		tooltipRef?.noteRouteChange();
	});

	onMount(() => {
		let active = true;
		const bootstrap = attachRemoteTipBootstrap((trigger) => {
			initialTrigger = trigger;
			void import('./RemoteMemberTooltip.svelte').then((mod) => {
				if (active) TooltipComp = mod.default;
			});
		});
		resetBootstrapKeyboard = bootstrap.resetKeyboard;
		return () => {
			active = false;
			resetBootstrapKeyboard = undefined;
			bootstrap.dispose();
		};
	});
</script>

{#if TooltipComp}
	<TooltipComp bind:this={tooltipRef} {organizationId} {snapshot} {routeKey} {initialTrigger} />
{/if}
