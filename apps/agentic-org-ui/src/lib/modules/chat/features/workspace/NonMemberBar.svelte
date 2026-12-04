<!--
  @component
  The strip above a conversation the viewer is not in. The org owner gets the read-only banner; anyone else gets Join
  or Request invitation, as Browse channels offers.
-->
<script lang="ts">
	import { Button } from '$lib/components/ui/button';
	import type { NonMemberView } from '$lib/modules/messaging/model';

	let {
		view,
		officeRunning = true,
		onjoin,
		onrequest
	}: {
		view: NonMemberView;
		officeRunning?: boolean;
		onjoin: () => Promise<void>;
		/** Absent when the office cannot take invitation requests: the button is not offered. */
		onrequest?: () => Promise<void>;
	} = $props();

	let busy = $state(false);
	let error = $state<string | undefined>();

	async function run(call: () => Promise<void>) {
		busy = true;
		error = undefined;
		try {
			await call();
		} catch (e) {
			error = (e as { message?: string }).message ?? 'That did not work.';
		} finally {
			busy = false;
		}
	}
</script>

{#if view.owner}
	<p
		class="mb-2 rounded-md bg-surface-raised px-3 py-2 text-sm/6 text-fg-secondary"
		data-testid="reading-as-owner"
	>
		You're reading as the owner. This conversation is read-only.
	</p>
{:else}
	<div
		class="mb-2 flex flex-wrap items-center gap-x-3 gap-y-2 rounded-md bg-surface-raised px-3 py-2 text-sm/6 text-fg-secondary"
		data-testid="non-member-bar"
	>
		<span class="min-w-0 flex-1 basis-48">You're not in this channel. You can read it.</span>
		{#if view.action === 'join'}
			<Button
				type="button"
				size="sm"
				variant="outline"
				disabled={!officeRunning || busy}
				onclick={() => run(onjoin)}>Join</Button
			>
		{:else if view.action === 'request' && !onrequest}
			<span class="text-xs/5 text-fg-muted">Ask a member to invite you</span>
		{:else if view.action === 'request' && onrequest}
			<Button
				type="button"
				size="sm"
				variant="outline"
				disabled={!officeRunning || busy}
				onclick={() => run(onrequest)}>Request invitation</Button
			>
		{:else if view.action === 'requested'}
			<span class="text-xs/5 text-fg-muted">Invitation requested</span>
		{/if}
		{#if error}<span class="w-full text-sm/6 text-danger" role="alert">{error}</span>{/if}
	</div>
{/if}
