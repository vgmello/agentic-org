<!--
  @component
  Accessible hover + keyboard-focus tooltip card for remote/external hybrid members
  (prototype-v6-2026-12-04 @ 60ea3be4b, TASK-441).
  Mounted outside overflow-clipped rails and zoomed Org Chart canvases with fixed viewport-clamped
  positioning, `role="tooltip"`, `aria-describedby` management, and Escape dismiss.
-->
<script lang="ts">
	import { onDestroy, onMount } from 'svelte';
	import Monitor from '@lucide/svelte/icons/monitor';
	import { memberPresence } from '$lib/platform/auth/presence-api';
	import { resolveExternalSessions } from '$lib/platform/workspace/presence';
	import type { OrgSnapshot } from '$lib/proto';
	import {
		buildRemoteMemberCardData,
		computeTooltipPosition,
		type RemoteMemberCardData
	} from './remote-member-tip';
	import type { RemoteTipTrigger } from './remote-tip-bootstrap';
	import {
		clearRemoteTipAria,
		REMOTE_TIP_ID,
		RemoteTipController,
		setRemoteTipAria
	} from './remote-tip-controller';

	let {
		organizationId,
		snapshot,
		routeKey,
		initialTrigger = null,
		previewCard
	}: {
		organizationId: string;
		snapshot?: OrgSnapshot;
		routeKey?: string;
		initialTrigger?: RemoteTipTrigger | null;
		/** Optional direct card model for SSR/component rendering tests. */
		previewCard?: RemoteMemberCardData;
	} = $props();

	let activeAnchor = $state.raw<HTMLElement | null>(null);
	let activeMemberId = $state<string | null>(null);
	let openedRouteKey = $state<string | undefined>(undefined);
	let tipEl: HTMLElement | null = null;
	let left = $state(0);
	let top = $state(0);

	const controller = new RemoteTipController({
		get tipElement() {
			return tipEl;
		},
		onShow(anchor, memberId) {
			activeAnchor = anchor;
			activeMemberId = memberId;
			openedRouteKey = routeKey;
		},
		onHide() {
			activeAnchor = null;
			activeMemberId = null;
		}
	});

	export function noteRouteChange(): void {
		controller.noteRouteChange();
	}

	const card = $derived.by((): RemoteMemberCardData | undefined => {
		if (previewCard) return previewCard;
		const memberId = activeMemberId;
		if (!memberId || !activeAnchor || !activeAnchor.isConnected || routeKey !== openedRouteKey)
			return undefined;
		const externalSessions = resolveExternalSessions(
			memberPresence.externalSessions(organizationId),
			memberPresence.ready(organizationId),
			snapshot?.members
		);
		const externalSession = externalSessions[memberId];
		if (!externalSession) return undefined;
		return buildRemoteMemberCardData({
			memberId,
			snapshot,
			externalSession,
			presence: memberPresence.words(organizationId)[memberId],
			focusTaskKey: memberPresence.tasks(organizationId)[memberId]
		});
	});

	/** Reactive attachment: binds aria-describedby, clamps fixed coordinates, and cleans up on hide/revocation. */
	function syncTooltip(node: HTMLElement) {
		tipEl = node;
		const anchor = activeAnchor;
		const currentCard = card;
		if (anchor && currentCard && anchor.isConnected) {
			setRemoteTipAria(anchor);
			const pos = computeTooltipPosition(
				anchor.getBoundingClientRect(),
				{ width: node.offsetWidth || 310, height: node.offsetHeight || 160 },
				{ width: window.innerWidth, height: window.innerHeight }
			);
			left = pos.left;
			top = pos.top;
		}
		return () => {
			if (tipEl === node) tipEl = null;
			if (anchor) clearRemoteTipAria(anchor);
			if (anchor && controller.activeAnchor === anchor && !card) {
				queueMicrotask(() => {
					if (controller.activeAnchor === anchor && !card) controller.hide();
				});
			}
		};
	}

	onMount(() => controller.attach(initialTrigger));
	onDestroy(() => controller.dispose());
</script>

{#if card}
	<div
		{@attach syncTooltip}
		id={REMOTE_TIP_ID}
		role="tooltip"
		data-testid="remote-member-tooltip"
		class="remote-tip"
		style:left="{left}px"
		style:top="{top}px"
		onpointerenter={() => controller.clearTimers()}
		onpointerleave={() => controller.scheduleHide()}
	>
		<div class="remote-tip-hd">
			<span class="remote-tip-title">
				<Monitor class="remote-tip-ico" aria-hidden="true" />
				<b>External hybrid</b>
			</span>
			<span class={['remote-tip-pres', `tone-${card.presenceTone}`]}>
				{card.presenceLabel}
			</span>
		</div>
		<dl class="remote-tip-dl">
			{#if card.teamNames.length > 0}
				<dt>{card.teamNames.length > 1 ? 'Teams' : 'Team'}</dt>
				<dd>{card.teamNames.join(', ')}</dd>
			{/if}
			{#if card.projectNames.length > 0}
				<dt>{card.projectNames.length > 1 ? 'Projects' : 'Project'}</dt>
				<dd>{card.projectNames.join(', ')}</dd>
			{/if}
			{#if card.focusTaskKey}
				<dt>Focus</dt>
				<dd class="font-mono">{card.focusTaskKey}</dd>
			{/if}
			<dt>Mode</dt>
			<dd>{card.modeText}</dd>
			<dt>Office</dt>
			<dd>{card.officeText}</dd>
			<dt>Lease</dt>
			<dd>
				<span class={['remote-lease', `is-${card.leaseTone}`]} data-lease-tone={card.leaseTone}>
					{card.leaseText}
				</span>
			</dd>
		</dl>
	</div>
{/if}

<style>
	.remote-tip {
		position: fixed;
		z-index: 1000;
		width: min(310px, calc(100vw - 20px));
		padding: 10px 12px;
		border-radius: var(--exec-ctrl-radius, 10px);
		background: var(--popover, var(--exec-surface));
		color: var(--exec-ink, var(--fg));
		box-shadow:
			inset 0 0 0 1px var(--exec-border-hi, var(--line-strong)),
			var(--tooltip-shadow);
		font-size: 0.75rem;
		line-height: 1.45;
	}
	.remote-tip-hd {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		padding-bottom: 8px;
		margin-bottom: 8px;
		border-bottom: 1px solid var(--exec-border, var(--line));
	}
	.remote-tip-title {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		color: var(--exec-ink, var(--fg));
	}
	.remote-tip-title :global(.remote-tip-ico) {
		width: 14px;
		height: 14px;
		flex: none;
		color: var(--tone-accent-ink, var(--brand-text));
	}
	.remote-tip-pres {
		padding: 2px 7px;
		border-radius: 999px;
		font-size: 0.6875rem;
		font-weight: 600;
		background: var(--surface-overlay, var(--exec-well));
		color: var(--exec-body, var(--fg-secondary));
	}
	.remote-tip-pres.tone-warn {
		color: var(--tone-warn-ink, var(--warning-text));
		background: var(--tone-warn-bg);
	}
	.remote-tip-pres.tone-accent {
		color: var(--tone-accent-ink, var(--brand-text));
		background: var(--tone-accent-bg);
	}
	.remote-tip-pres.tone-ok {
		color: var(--tone-ok-ink, var(--positive-text));
		background: var(--tone-ok-bg);
	}
	.remote-tip-pres.tone-bad {
		color: var(--tone-bad-ink, var(--danger-text));
		background: var(--tone-bad-bg);
	}
	.remote-tip-dl {
		display: grid;
		grid-template-columns: 68px minmax(0, 1fr);
		gap: 5px 8px;
		margin: 0;
	}
	.remote-tip-dl dt {
		color: var(--exec-muted, var(--fg-muted));
		font-weight: 500;
	}
	.remote-tip-dl dd {
		margin: 0;
		color: var(--exec-body, var(--fg-secondary));
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.remote-lease {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		font-weight: 500;
	}
	.remote-lease::before {
		content: '';
		width: 6px;
		height: 6px;
		border-radius: 999px;
		flex: none;
		background: var(--tone-ok);
	}
	.remote-lease.is-ok {
		color: var(--tone-ok-ink, var(--positive-text));
	}
	.remote-lease.is-warn {
		color: var(--tone-warn-ink, var(--warning-text));
	}
	.remote-lease.is-warn::before {
		background: var(--tone-warn);
	}
	.remote-lease.is-bad {
		color: var(--tone-bad-ink, var(--danger-text));
	}
	.remote-lease.is-bad::before {
		background: var(--tone-bad);
	}
</style>
