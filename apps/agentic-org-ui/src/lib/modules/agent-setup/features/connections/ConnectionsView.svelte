<!--
  @component
  The provider connections list and its states (T-A328 slice P5), from props only: loading, error with the
  structured code and Retry, empty, or one divided row per connection (name, provider, readiness word, models,
  offices ready). "Add connection" shows only when `mayCreate`. Readiness is a word and a shape, never colour alone.
-->
<script lang="ts">
	import EmptyState from '$lib/components/EmptyState.svelte';
	import ErrorState from '$lib/components/ErrorState.svelte';
	import PageHeader from '$lib/components/PageHeader.svelte';
	import SkeletonRows from '$lib/components/SkeletonRows.svelte';
	import StatusPill from '$lib/components/StatusPill.svelte';
	import { mobileButton } from '$lib/components/classes';
	import { tone } from '$lib/components/pills';
	import { Button } from '$lib/components/ui/button';
	import type { AgentSetupState } from '../../agent-setup.svelte';
	import type { ConnectionDisplay } from '../../connections-present';
	import {
		modelsText,
		officesText,
		overallStatus,
		providerLabel,
		readinessTone,
		readinessWord,
		sortConnections
	} from './words';

	let {
		state: loadState,
		connections,
		mayCreate,
		includeArchived = false,
		onadd,
		onretry,
		onselect,
		ontogglearchived
	}: {
		state: AgentSetupState;
		connections: readonly ConnectionDisplay[];
		/** The server allows only the organization owner to create and manage connections. */
		mayCreate: boolean;
		includeArchived?: boolean;
		onadd: () => void;
		onretry: () => void;
		onselect?: (connection: ConnectionDisplay) => void;
		ontogglearchived?: (includeArchived: boolean) => void;
	} = $props();

	const rows = $derived(sortConnections(connections));
	const failure = $derived(
		loadState.phase === 'error'
			? loadState
			: loadState.phase === 'loading'
				? loadState.failure
				: undefined
	);
	const TONE = { ok: tone.ok, owner: tone.owner, bad: tone.bad, neutral: tone.neutral } as const;
</script>

<!-- The one Add button lives in the header, which stays mounted while the list reloads, so the dialog's focus return never loses its opener. -->
{#snippet add()}
	<Button class="min-h-9 {mobileButton}" onclick={onadd}>Add connection</Button>
{/snippet}

<PageHeader
	id="connections-heading"
	title="Provider connections"
	count={loadState.phase === 'ready' ? rows.length : undefined}
	countLabel={rows.length === 1 ? 'connection' : 'connections'}
	description="Subscriptions the agent runtimes sign in with, and which offices can use them."
	actions={mayCreate ? add : undefined}
	showSearch={false}
/>

{#if ontogglearchived}
	<div
		class="flex items-center justify-end border-b border-line-subtle px-[min(1rem,16px)] py-2 min-[640px]:px-6 min-[1024px]:px-8"
	>
		<label
			class="inline-flex min-h-11 cursor-pointer items-center gap-2 text-sm text-fg-secondary min-[640px]:min-h-9"
		>
			<input
				type="checkbox"
				class="size-4 accent-primary focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus"
				checked={includeArchived}
				onchange={(e) => ontogglearchived(e.currentTarget.checked)}
			/>
			<span>Show archived</span>
		</label>
	</div>
{/if}

{#if failure}
	<!-- Stays mounted while Retry reloads, so focus stays on the Retry button. -->
	<ErrorState
		title="Couldn't load provider connections"
		message="{failure.message} (code: {failure.code})"
		{onretry}
		retrying={loadState.phase === 'loading'}
	/>
{:else if loadState.phase === 'loading' && rows.length === 0}
	<SkeletonRows label="provider connections" rows={4} />
{:else if rows.length === 0}
	<EmptyState
		title="No provider connections yet"
		description="A connection lets an office's agent runtimes sign in to a provider.{mayCreate
			? ' Use Add connection above to get started.'
			: ''}"
	/>
{:else}
	<ul
		role="list"
		class="divide-y divide-line-subtle px-[min(1rem,16px)] min-[640px]:px-6 min-[1024px]:px-8"
		aria-labelledby="connections-heading"
		aria-busy={loadState.phase === 'loading'}
	>
		{#each rows as connection (connection.id)}
			{@const status = overallStatus(connection.offices)}
			<li
				class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 py-4"
				data-connection={connection.id}
				data-archived={connection.archived ? 'true' : undefined}
			>
				<div class="min-w-0 flex-1">
					<div class="flex flex-wrap items-center gap-2">
						<p class="text-sm/6 font-semibold text-fg [overflow-wrap:anywhere]">
							{connection.displayName}
						</p>
						{#if connection.archived}
							<StatusPill label="Archived" class={tone.neutral} data-connection-state="archived" />
						{:else if !connection.enabled}
							<StatusPill label="Disabled" class={tone.owner} data-connection-state="disabled" />
						{/if}
					</div>
					<p class="text-xs/5 text-fg-muted [overflow-wrap:anywhere]">
						{providerLabel(connection.provider)} · {modelsText(connection.discoveredModelCount)} ·
						{officesText(connection.offices)} ·
						<span class="font-mono">{connection.slug}</span>
					</p>
				</div>
				<div class="flex flex-wrap items-center gap-2.5">
					<StatusPill
						label={readinessWord(status)}
						class={TONE[readinessTone(status)]}
						data-readiness={status ?? 'unreported'}
					/>
					{#if onselect}
						<Button
							type="button"
							variant="outline"
							size="sm"
							class="min-h-9 [@media(pointer:coarse)]:min-h-11 {mobileButton}"
							aria-label="{mayCreate ? 'Edit' : 'View'} {connection.displayName}"
							onclick={() => onselect(connection)}
						>
							{mayCreate ? 'Edit' : 'View'}
						</Button>
					{/if}
				</div>
			</li>
		{/each}
	</ul>
{/if}
