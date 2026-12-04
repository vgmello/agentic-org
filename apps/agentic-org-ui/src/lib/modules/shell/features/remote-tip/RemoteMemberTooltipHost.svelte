<script lang="ts">
	import { onMount } from 'svelte';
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
	let initialTrigger = $state.raw<RemoteTipTrigger | null>(null);

	onMount(() => {
		let active = true;
		const stop = attachRemoteTipBootstrap((trigger) => {
			initialTrigger = trigger;
			void import('./RemoteMemberTooltip.svelte').then((mod) => {
				if (active) TooltipComp = mod.default;
			});
		});
		return () => {
			active = false;
			stop();
		};
	});
</script>

{#if TooltipComp}
	<TooltipComp {organizationId} {snapshot} {routeKey} {initialTrigger} />
{/if}
