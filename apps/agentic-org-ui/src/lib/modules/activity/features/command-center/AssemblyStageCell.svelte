<script lang="ts">
	import { resolve } from '$app/paths';
	import Flag from '@lucide/svelte/icons/flag';
	import type { AssemblyChip, AssemblyStage } from './assembly-model';

	let {
		stage,
		chips
	}: {
		stage: AssemblyStage;
		chips: readonly AssemblyChip[];
	} = $props();

	const isActiveStage = $derived(stage === 'agents' || stage === 'ci');
</script>

<td>
	<div class="assembly-cell">
		{#if chips.length === 0}
			<span class="assembly-dash" aria-label="None">—</span>
		{:else}
			{#each chips as chip (chip.id)}
				{@const hasProgress = isActiveStage && chip.progressPct !== undefined}
				{@const showActiveCard =
					isActiveStage &&
					(hasProgress || Boolean(chip.agentFirstName) || Boolean(chip.totalTimeLabel))}
				{@const opensDialog = chip.href.startsWith('/work/')}
				<a
					href={resolve(chip.href as '/work')}
					class="assembly-chip"
					data-chip-id={chip.id}
					data-stage={stage}
					data-active-card={showActiveCard ? '' : undefined}
					data-progress={hasProgress ? chip.progressPct : undefined}
					aria-haspopup={opensDialog ? 'dialog' : undefined}
					title={chip.tooltip}
				>
					{#if showActiveCard}
						{#if hasProgress}
							<span
								class="chip-fill"
								role="progressbar"
								aria-label="{chip.title} progress"
								aria-valuemin="0"
								aria-valuemax="100"
								aria-valuenow={chip.progressPct}
								style:width="{chip.progressPct}%"
							></span>
						{/if}
						<span class="assembly-chip-top">
							<span class="assembly-chip-id">
								{#if stage === 'agents' && !chip.agentFirstName}
									<span class="agent-pulse-dot" aria-hidden="true"></span>
								{/if}
								<span>{chip.shortId}</span>
							</span>
							{#if hasProgress}
								<span class="chip-pct" aria-hidden="true">{chip.progressPct}%</span>
							{/if}
						</span>
						{#if chip.agentFirstName || chip.totalTimeLabel}
							<span class="chip-agent">
								{#if chip.agentFirstName}
									<span class="chip-initial" aria-hidden="true">
										{chip.agentFirstName.charAt(0)}
									</span>
									<span class="chip-who">{chip.agentFirstName}</span>
								{/if}
								{#if chip.totalTimeLabel}
									<span class="chip-time">{chip.totalTimeLabel}</span>
								{/if}
							</span>
						{/if}
					{:else}
						{#if stage === 'review' && chip.inboxId}
							<Flag class="size-3.5 shrink-0" aria-hidden="true" />
						{:else if stage === 'agents'}
							<span class="agent-pulse-dot" aria-hidden="true"></span>
						{/if}
						<span class="assembly-chip-id">{chip.shortId}</span>
					{/if}
				</a>
			{/each}
		{/if}
	</div>
</td>

<style>
	td {
		padding: 10px 10px;
		text-align: start;
		vertical-align: top;
		border-inline-start: 1px solid var(--line);
	}
	.assembly-cell {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
	}
	.assembly-chip {
		--stage-color: var(--fg-secondary);
		--stage-bg: var(--exec-well);
		--stage-ring: var(--exec-border-hi);
		position: relative;
		display: inline-flex;
		align-items: center;
		gap: 5px;
		min-height: 36px;
		max-width: 100%;
		padding: 4px 10px;
		border-radius: var(--exec-sm-radius, 6px);
		background: var(--stage-bg);
		box-shadow: inset 0 0 0 1px var(--stage-ring);
		color: var(--stage-color);
		font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
		font-size: 0.75rem;
		font-weight: 550;
		line-height: 1.25;
		text-decoration: none;
		overflow: hidden;
		isolation: isolate;
		overflow-wrap: anywhere;
		transition: box-shadow 0.15s ease;
	}
	.assembly-chip[data-active-card] {
		display: flex;
		flex-direction: column;
		align-items: stretch;
		justify-content: center;
		gap: 4px;
		width: 100%;
		max-width: 176px;
		padding: 5px 7px;
		background: color-mix(in srgb, var(--stage-bg) 70%, transparent);
		box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--stage-color) 34%, transparent);
		overflow-wrap: normal;
	}
	.chip-fill {
		position: absolute;
		inset: 0 auto 0 0;
		z-index: 0;
		pointer-events: none;
		background: linear-gradient(
			90deg,
			color-mix(in srgb, var(--stage-color) 16%, transparent) 0%,
			color-mix(in srgb, var(--stage-color) 32%, transparent) 100%
		);
		border-inline-end: 1px solid color-mix(in srgb, var(--stage-color) 55%, transparent);
		transition: width 260ms linear;
	}
	.assembly-chip > :not(.chip-fill) {
		position: relative;
		z-index: 1;
	}
	.assembly-chip:hover,
	.assembly-chip:focus-visible {
		box-shadow: inset 0 0 0 1.5px var(--stage-color);
	}
	.assembly-chip:focus-visible {
		outline: 2px solid var(--focus);
		outline-offset: 1px;
	}
	.assembly-chip[data-stage='agents'] {
		--stage-color: var(--tone-accent-ink);
		--stage-bg: var(--tone-accent-bg);
		--stage-ring: var(--tone-accent-ring);
	}
	.assembly-chip[data-stage='ci'] {
		--stage-color: var(--exec-sky);
		--stage-bg: var(--exec-sky-bg);
		--stage-ring: var(--exec-sky-ring);
	}
	.assembly-chip[data-stage='review'] {
		--stage-color: var(--exec-warn);
		--stage-bg: var(--exec-warn-bg);
		--stage-ring: var(--exec-warn-ring);
	}
	.assembly-chip[data-stage='merged'] {
		--stage-color: var(--exec-ok);
		--stage-bg: var(--exec-ok-bg);
		--stage-ring: var(--exec-ok-ring);
	}
	.assembly-chip-top {
		display: flex;
		align-items: baseline;
		justify-content: space-between;
		gap: 6px;
		line-height: 1.25;
	}
	.assembly-chip-id {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		white-space: nowrap;
		font-weight: 550;
	}
	.chip-pct {
		flex: none;
		white-space: nowrap;
		color: var(--exec-ink);
		font-size: 0.6875rem;
		font-weight: 600;
		font-variant-numeric: tabular-nums;
	}
	.chip-agent {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		min-width: 0;
		font-family: var(--font-sans, inherit);
		font-size: 0.6875rem;
		font-weight: 500;
		line-height: 1.2;
		color: var(--fg-secondary);
	}
	.chip-initial {
		position: relative;
		display: inline-grid;
		place-items: center;
		width: 16px;
		height: 16px;
		flex: none;
		border-radius: 999px;
		background: color-mix(in srgb, var(--stage-color) 22%, transparent);
		box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--stage-color) 50%, transparent);
		color: var(--exec-ink);
		font-size: 0.625rem;
		font-weight: 700;
		line-height: 1;
		text-transform: uppercase;
	}
	.assembly-chip[data-stage='agents'] .chip-initial::after {
		content: '';
		position: absolute;
		right: -2px;
		bottom: -2px;
		width: 6px;
		height: 6px;
		border-radius: 999px;
		background: var(--tone-ok);
		box-shadow: 0 0 0 1.5px var(--assembly-surface, var(--exec-surface));
		animation: assembly-pulse 1.6s ease-in-out infinite;
	}
	.chip-who {
		flex: 1 1 auto;
		min-width: 0;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}
	.chip-time {
		flex: none;
		margin-inline-start: auto;
		font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
		font-size: 0.65625rem;
		color: var(--fg-secondary);
		white-space: nowrap;
		font-variant-numeric: tabular-nums;
	}
	.agent-pulse-dot {
		width: 6px;
		height: 6px;
		border-radius: 999px;
		background: var(--tone-ok);
		flex-shrink: 0;
		animation: assembly-pulse 1.6s ease-in-out infinite;
	}
	@keyframes assembly-pulse {
		0%,
		100% {
			opacity: 1;
		}
		50% {
			opacity: 0.35;
		}
	}
	.assembly-dash {
		color: var(--fg-secondary);
		font-size: 0.8125rem;
		line-height: 36px;
	}
	@media (width < 40rem), (pointer: coarse) {
		.assembly-chip {
			min-height: 44px;
			padding: 6px 12px;
		}
		.assembly-chip[data-active-card] {
			padding: 6px 10px;
		}
		.assembly-dash {
			line-height: 44px;
		}
	}
	@media (prefers-reduced-motion: reduce) {
		.agent-pulse-dot,
		.assembly-chip[data-stage='agents'] .chip-initial::after {
			animation: none;
		}
		.assembly-chip,
		.chip-fill {
			transition: none;
		}
	}
	@media (forced-colors: active) {
		.assembly-chip {
			border: 1px solid CanvasText;
		}
		.chip-fill {
			border-inline-end: 2px solid Highlight;
		}
	}
</style>
