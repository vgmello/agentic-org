<!--
  @component
  Detected local CLI runtimes section for Organization settings › Agent runtimes (TASK-418 / T-A785).
  Loads independently from model profiles so a CLI probe failure never blocks configured profiles.
  Status is always shown with words, an icon shape, and semantic tokens (never colour alone).
-->
<script lang="ts">
	import EmptyState from '$lib/components/EmptyState.svelte';
	import ErrorState from '$lib/components/ErrorState.svelte';
	import SkeletonRows from '$lib/components/SkeletonRows.svelte';
	import StatusPill from '$lib/components/StatusPill.svelte';
	import { tone } from '$lib/components/pills';
	import { cn } from '$lib/utils';
	import type { AgentSetupState } from '../../agent-setup.svelte';
	import type { DetectedCliRuntime } from '../../types';
	import { installedCountText, protocolLabel, providerTypeLabel } from './status';

	let {
		state,
		runtimes,
		onretry
	}: {
		state: AgentSetupState;
		runtimes: readonly DetectedCliRuntime[];
		onretry: () => void;
	} = $props();

	const failure = $derived(
		state.phase === 'error' ? state : state.phase === 'loading' ? state.failure : undefined
	);
	const installedCount = $derived(runtimes.filter((r) => r.installed).length);
	/** A status pill keeps whole words and wraps instead of truncating. */
	const wraps = 'rounded-lg text-left [&>span]:overflow-visible [&>span]:whitespace-normal';

	function metaParts(runtime: DetectedCliRuntime): string[] {
		const parts: string[] = [];
		if (runtime.providerType) parts.push(providerTypeLabel(runtime.providerType));
		if (runtime.protocol) parts.push(protocolLabel(runtime.protocol));
		return parts;
	}
</script>

<section
	aria-labelledby="detected-cli-runtimes-heading"
	class="mt-6 border-t border-line-subtle"
	data-detected-cli-runtimes
>
	<div
		class="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 px-4 pt-6 pb-3 min-[640px]:px-6 min-[1024px]:px-8"
	>
		<div>
			<h3
				id="detected-cli-runtimes-heading"
				tabindex="-1"
				class="text-base/6 font-semibold tracking-[-0.01em] text-fg focus:outline-none"
			>
				Detected CLI runtimes
			</h3>
			<p class="mt-0.5 text-sm/6 text-fg-muted">
				Local agent CLI binaries detected on this office host.
			</p>
		</div>
		{#if state.phase === 'ready' && runtimes.length > 0}
			<p class="text-xs/5 text-fg-muted tabular-nums" data-installed-count>
				{installedCountText(installedCount, runtimes.length)}
			</p>
		{/if}
	</div>

	{#if failure}
		<ErrorState
			title="Couldn't check detected CLI runtimes"
			message="{failure.message} (code: {failure.code})"
			level={4}
			{onretry}
			retrying={state.phase === 'loading'}
		/>
	{:else if state.phase === 'loading' && runtimes.length === 0}
		<SkeletonRows label="detected CLI runtimes" rows={3} />
	{:else if runtimes.length === 0}
		<EmptyState
			title="No CLI runtimes reported"
			description="No supported local agent CLI binaries were reported by this office."
			level={4}
		/>
	{:else}
		<ul
			role="list"
			aria-labelledby="detected-cli-runtimes-heading"
			aria-busy={state.phase === 'loading'}
			class="divide-y divide-line-subtle px-4 min-[640px]:px-6 min-[1024px]:px-8"
		>
			{#each runtimes as runtime (runtime.runtimeId)}
				{@const meta = metaParts(runtime)}
				<li
					class="flex flex-wrap items-start justify-between gap-x-4 gap-y-2 py-4"
					data-cli-runtime={runtime.runtimeId}
					data-installed={runtime.installed ? 'true' : 'false'}
				>
					<div class="min-w-0 flex-1 space-y-1">
						<div class="flex flex-wrap items-baseline gap-x-2.5 gap-y-1">
							<span class="text-sm/6 font-semibold text-fg [overflow-wrap:anywhere]">
								{runtime.displayName}
							</span>
							<code
								class="rounded bg-surface-raised px-1.5 py-0.5 font-mono text-xs/5 text-fg-secondary"
								data-binary-name
							>
								{runtime.binaryName}
							</code>
						</div>
						{#if meta.length > 0}
							<p class="text-xs/5 text-fg-muted [overflow-wrap:anywhere]" data-runtime-meta>
								{meta.join(' · ')}
							</p>
						{/if}
						{#if runtime.binaryPath}
							<p
								class="font-mono text-xs/5 text-fg-muted [overflow-wrap:anywhere]"
								data-binary-path
							>
								{runtime.binaryPath}
							</p>
						{/if}
					</div>
					<StatusPill
						label={runtime.installed ? 'Installed' : 'Not installed'}
						class={cn(runtime.installed ? tone.ok : tone.neutral, wraps)}
						data-cli-status={runtime.installed ? 'installed' : 'not_installed'}
					>
						{#snippet icon()}
							<svg viewBox="0 0 16 16" class="size-4 fill-current" aria-hidden="true">
								{#if runtime.installed}
									<path
										fill-rule="evenodd"
										d="M8 15A7 7 0 1 0 8 1a7 7 0 0 0 0 14Zm3.844-8.791a.75.75 0 0 0-1.188-.918l-3.7 4.79-1.649-1.833a.75.75 0 1 0-1.114 1.004l2.25 2.5a.75.75 0 0 0 1.15-.043l4.25-5.5Z"
										clip-rule="evenodd"
									/>
								{:else}
									<path
										fill-rule="evenodd"
										d="M8 15A7 7 0 1 0 8 1a7 7 0 0 0 0 14ZM5.25 7.25a.75.75 0 0 0 0 1.5h5.5a.75.75 0 0 0 0-1.5h-5.5Z"
										clip-rule="evenodd"
									/>
								{/if}
							</svg>
						{/snippet}
					</StatusPill>
				</li>
			{/each}
		</ul>
	{/if}
</section>
