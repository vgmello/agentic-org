<!--
  @component
  Organization settings › Agent runtimes (prototype v6 P6): each model profile with its connections in the server's
  fallback order (position, name, one readiness word with a shape), the ready count and the models it offers. A
  connection the profile names but the list lacks is shown flagged "Missing", never hidden. States: loading, error
  with the structured code and Retry (`controller.reload()`), no profiles. The route owns `controller.sync()` and
  `dispose()`. Left out: detected CLI runtimes (no route yet, TASK-418), verify state and estimates.
-->
<script lang="ts">
	import EmptyState from '$lib/components/EmptyState.svelte';
	import ErrorState from '$lib/components/ErrorState.svelte';
	import PageHeader from '$lib/components/PageHeader.svelte';
	import SkeletonRows from '$lib/components/SkeletonRows.svelte';
	import StatusPill from '$lib/components/StatusPill.svelte';
	import { tone } from '$lib/components/pills';
	import { cn } from '$lib/utils';
	import type { AgentSetupController } from '../../agent-setup.svelte';
	import {
		STATUS_WORD,
		connectionStatus,
		readyCountText,
		type ConnectionStatusKind
	} from './status';

	let { controller }: { controller: AgentSetupController } = $props();

	const profiles = $derived(controller.profiles);
	const state = $derived(controller.state);
	const TONE: Record<ConnectionStatusKind, string> = {
		ready: tone.ok,
		not_ready: tone.neutral,
		disabled: tone.neutral,
		missing: tone.owner
	};
	/** A status pill keeps whole words and wraps instead of truncating. */
	const wraps = 'rounded-lg text-left [&>span]:overflow-visible [&>span]:whitespace-normal';
</script>

<PageHeader
	id="agent-runtimes-heading"
	title="Agent runtimes"
	count={state.phase === 'ready' ? profiles.length : undefined}
	countLabel={profiles.length === 1 ? 'model profile' : 'model profiles'}
	description="A model profile lists provider connections in the order they are tried."
/>

{#if state.phase === 'loading'}
	<SkeletonRows label="agent runtimes" rows={4} />
{:else if state.phase === 'error'}
	<ErrorState
		title="Couldn't load agent runtimes"
		message="{state.message} (code: {state.code})"
		onretry={() => controller.reload()}
	/>
{:else if profiles.length === 0}
	<EmptyState
		title="No model profiles yet"
		description="A model profile groups provider connections for agents to run on. None is configured for this organization."
		level={3}
	/>
{:else}
	<ul
		role="list"
		aria-labelledby="agent-runtimes-heading"
		class="divide-y divide-line-subtle px-4 min-[640px]:px-6 min-[1024px]:px-8"
	>
		{#each profiles as profile (profile.id)}
			<li class="py-4" data-profile={profile.id}>
				<div class="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
					<h3 class="text-sm/6 font-semibold text-fg [overflow-wrap:anywhere]">{profile.name}</h3>
					<p class="text-xs/5 text-fg-muted" data-ready-count>
						{readyCountText(profile.readyCount, profile.connections.length)}
					</p>
				</div>
				{#if profile.connections.length === 0}
					<p class="mt-2 text-sm/6 text-fg-muted">No connections in this profile.</p>
				{:else}
					<ol
						aria-label="{profile.name} connections, in the order they are tried"
						class="mt-2 flex flex-col gap-2"
					>
						{#each profile.connections as c, index (c.id)}
							{@const status = connectionStatus(c)}
							<li
								class="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm/6"
								data-connection={c.id}
								data-status={status}
							>
								<span class="w-5 shrink-0 text-xs/5 text-fg-muted tabular-nums" aria-hidden="true"
									>{index + 1}.</span
								>
								<span class="min-w-0 font-medium text-fg-secondary [overflow-wrap:anywhere]">
									{c.displayName}
									{#if !c.known}<span class="font-normal text-fg-muted">
											(not in the connection list)</span
										>{/if}
								</span>
								{#if c.provider}<span class="font-mono text-xs/5 text-fg-muted">{c.provider}</span
									>{/if}
								<StatusPill label={STATUS_WORD[status]} class={cn(TONE[status], wraps)}>
									{#snippet icon()}
										<svg viewBox="0 0 16 16" class="size-4 fill-current" aria-hidden="true">
											{#if status === 'ready'}
												<path
													fill-rule="evenodd"
													d="M8 15A7 7 0 1 0 8 1a7 7 0 0 0 0 14Zm3.844-8.791a.75.75 0 0 0-1.188-.918l-3.7 4.79-1.649-1.833a.75.75 0 1 0-1.114 1.004l2.25 2.5a.75.75 0 0 0 1.15-.043l4.25-5.5Z"
													clip-rule="evenodd"
												/>
											{:else if status === 'missing'}
												<path
													fill-rule="evenodd"
													d="M6.701 2.25c.577-1 2.02-1 2.598 0l5.196 9a1.5 1.5 0 0 1-1.299 2.25H2.804a1.5 1.5 0 0 1-1.3-2.25l5.197-9ZM8 4a.75.75 0 0 1 .75.75v3a.75.75 0 1 1-1.5 0v-3A.75.75 0 0 1 8 4Zm0 8a1 1 0 1 0 0-2 1 1 0 0 0 0 2Z"
													clip-rule="evenodd"
												/>
											{:else if status === 'disabled'}
												<path d="M3 7.25h10v1.5H3z" />
											{:else}
												<circle
													cx="8"
													cy="8"
													r="5"
													fill="none"
													stroke="currentColor"
													stroke-width="1.5"
												/>
											{/if}
										</svg>
									{/snippet}
								</StatusPill>
							</li>
						{/each}
					</ol>
				{/if}
				{#if profile.models}
					<div class="mt-3">
						<p class="text-xs/5 font-semibold text-fg-muted">Models</p>
						{#if profile.models.length === 0}
							<p class="text-sm/6 text-fg-muted">No models reported.</p>
						{:else}
							<ul role="list" class="mt-1 flex flex-wrap gap-x-4 gap-y-1">
								{#each profile.models as model (model.id)}
									<li class="font-mono text-xs/5 text-fg-secondary">
										{model.id}
										<span class="font-sans text-fg-muted"
											>· {model.ready} of {model.supporting} ready{model.stale
												? ', may be out of date'
												: ''}</span
										>
									</li>
								{/each}
							</ul>
						{/if}
					</div>
				{/if}
			</li>
		{/each}
	</ul>
{/if}
