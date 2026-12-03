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
		onadd,
		onretry
	}: {
		state: AgentSetupState;
		connections: readonly ConnectionDisplay[];
		/** The server allows only the organization owner to create connections. */
		mayCreate: boolean;
		onadd: () => void;
		onretry: () => void;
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
				class="flex flex-wrap items-start justify-between gap-x-4 gap-y-2 py-4"
				data-connection={connection.id}
			>
				<div class="min-w-0">
					<p class="text-sm/6 font-semibold text-fg [overflow-wrap:anywhere]">
						{connection.displayName}{#if !connection.enabled}<span
								class="font-normal text-fg-muted"
							>
								(disabled)</span
							>{/if}
					</p>
					<p class="text-xs/5 text-fg-muted [overflow-wrap:anywhere]">
						{providerLabel(connection.provider)} · {modelsText(connection.discoveredModelCount)} ·
						{officesText(connection.offices)}
					</p>
				</div>
				<StatusPill
					label={readinessWord(status)}
					class={TONE[readinessTone(status)]}
					data-readiness={status ?? 'unreported'}
				/>
			</li>
		{/each}
	</ul>
{/if}
