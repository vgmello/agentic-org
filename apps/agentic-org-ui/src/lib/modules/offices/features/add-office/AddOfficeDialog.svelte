<!--
  @component
  Add office (offices-and-teams-ux §6.2, OFC-2, OFC-3, OFC-7, OFC-29..31): a unique name, then On this instance (the administrator
  only) or On another machine. An invitation is shown once. Adding on this instance shows Creating, Synchronizing and Ready
  separately, and may wait for running agents to stop; closing the dialog doesn't cancel it.
-->
<script lang="ts">
	import { onDestroy, tick } from 'svelte';
	import { toast } from 'svelte-sonner';
	import { toAppError } from '$lib/proto';
	import { trimWhiteSpace, validateName } from '$lib/name';
	import { Button } from '$lib/components/ui/button';
	import {
		Dialog,
		DialogContent,
		DialogDescription,
		DialogFooter,
		DialogHeader,
		DialogTitle
	} from '$lib/components/ui/dialog';
	import { Input } from '$lib/components/ui/input';
	import { Label } from '$lib/components/ui/label';
	import { errorClass, helpClass, inputClass, mobileButton } from '$lib/components/classes';
	import { officesApi } from '../../api';
	import { waitingText } from '../../copy';
	import type { AddProgress, Issued, PendingAdd } from '../../types';
	import InvitationPanel from './InvitationPanel.svelte';

	type Stage = 'form' | 'working' | 'waiting' | 'invitation' | 'refused' | 'failed' | 'unchecked';

	let {
		open = $bindable(false),
		organizationId,
		canAddOnInstance,
		canInvite,
		resume,
		onchanged,
		onCloseAutoFocus
	}: {
		open: boolean;
		organizationId: string;
		/** Only an owner who is also the administrator is offered On this instance (OFC-7). */
		canAddOnInstance: boolean;
		/** Only HQ's owner is offered Invite another machine, and only where the API can issue one. */
		canInvite: boolean;
		/** A waiting add whose pending row was chosen: open on its Waiting state. */
		resume?: PendingAdd | undefined;
		onchanged: () => void | Promise<void>;
		onCloseAutoFocus?: (event: Event) => void;
	} = $props();

	let stage = $state<Stage>('form');
	let name = $state('');
	let where = $state<'instance' | 'machine'>('instance');
	let nameError = $state<string | undefined>();
	let error = $state<string | undefined>();
	let note = $state<string | undefined>();
	let busy = $state(false);
	let operationId = $state<string | undefined>();
	let progress = $state<AddProgress | undefined>();
	let issued = $state<Issued | undefined>();
	let nameInput = $state<HTMLInputElement | null>(null);
	let timer: ReturnType<typeof setTimeout> | undefined;
	let watchSeq = 0;
	let destroyed = false;
	function stopWatching() {
		watchSeq += 1;
		clearTimeout(timer);
		timer = undefined;
	}
	onDestroy(() => {
		destroyed = true;
		stopWatching();
	});

	function resetOnOpen(event: Event) {
		// Only opening resets the form: a list that reloads behind the dialog must not clear what was typed.
		stopWatching();
		error = undefined;
		note = undefined;
		nameError = undefined;
		issued = undefined;
		progress = undefined;
		if (resume) {
			name = resume.name;
			operationId = resume.id;
			stage = 'waiting';
			watch(resume.id);
		} else {
			name = '';
			operationId = undefined;
			stage = 'form';
			where = canAddOnInstance || !canInvite ? 'instance' : 'machine';
		}
		// Stage may transition from a non-form branch (invitation/refused/failed/unchecked) back to the form;
		// focus the office name input after the DOM flushes so Bits UI does not focus an unmounting node.
		event.preventDefault();
		void tick().then(() => nameInput?.focus());
	}

	const trimmed = $derived(trimWhiteSpace(name));
	function checkName(): string | undefined {
		const check = validateName(name, 'Enter a name for the office.');
		return check.ok ? undefined : check.message;
	}

	function isCurrentWatch(seq: number, id: string): boolean {
		return !destroyed && seq === watchSeq && operationId === id;
	}

	async function applyProgress(next: AddProgress): Promise<boolean> {
		progress = next;
		if (next.phase === 'waiting') {
			stage = 'waiting';
			return true;
		}
		if (next.phase === 'creating' || next.phase === 'synchronizing') {
			stage = 'working';
			return true;
		}
		stopWatching();
		if (next.phase === 'ready') {
			open = false;
			toast.success(`${name} added. It's starting.`);
		} else if (next.phase === 'failed') {
			error = next.reason;
			stage = 'failed';
		} else {
			note = `${name} wasn't added.`;
			stage = 'form';
		}
		await onchanged();
		return false;
	}

	function watch(id: string) {
		if (destroyed) return;
		stopWatching();
		const seq = watchSeq;
		const poll = async () => {
			if (!isCurrentWatch(seq, id)) return;
			try {
				const next = await officesApi.addProgress(organizationId, id);
				if (!isCurrentWatch(seq, id)) return;
				const keepPolling = await applyProgress(next);
				if (keepPolling && isCurrentWatch(seq, id)) {
					timer = setTimeout(poll, 700);
				}
			} catch (e) {
				if (!isCurrentWatch(seq, id)) return;
				// Reading the progress failed, not the add: it may still be running at HQ. Keep the operation and offer
				// to check it again; never a new add (§6.2: an idempotent retry).
				stopWatching();
				error = `Can't check how adding ${name} is going: ${toAppError(e).message}`;
				stage = 'unchecked';
			}
		};
		void poll();
	}

	function applySubmitFailure(e: unknown) {
		const failure = toAppError(e);
		if (failure.code === 'not_administrator') {
			stage = 'refused';
			error = failure.message;
		} else if (failure.code === 'already_exists' || failure.code === 'invalid_name') {
			nameError = failure.message;
			nameInput?.focus();
		} else {
			error = failure.message;
		}
	}

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		if (busy) return;
		nameError = checkName();
		if (nameError) return nameInput?.focus();
		busy = true;
		error = undefined;
		try {
			if (where === 'machine') {
				issued = await officesApi.invite(organizationId, trimmed);
				if (destroyed) return;
				stage = 'invitation';
				await onchanged();
			} else {
				const started = await officesApi.addOnInstance(organizationId, trimmed);
				if (destroyed) return;
				operationId = started.operationId;
				stage = 'working';
				progress = { phase: 'creating' };
				watch(started.operationId);
			}
		} catch (e) {
			if (!destroyed) applySubmitFailure(e);
		} finally {
			busy = false;
		}
	}

	async function cancel() {
		if (!operationId || busy) return;
		busy = true;
		try {
			const cancelled = await officesApi.cancelAdd(organizationId, operationId);
			if (cancelled) {
				stopWatching();
				note = `${name} wasn't added.`;
				stage = 'form';
				await onchanged();
			} else note = `Too late to cancel: ${name} is being added now.`;
		} catch (e) {
			error = toAppError(e).message;
		} finally {
			busy = false;
		}
	}

	function inviteInstead() {
		where = 'machine';
		error = undefined;
		stage = 'form';
	}
	const readOnly = $derived(stage === 'working' || stage === 'waiting');
	const title = $derived(
		stage === 'invitation' && issued
			? `Invitation for ${issued.invitation.officeName}`
			: canAddOnInstance
				? 'Add office'
				: 'Add an office on another machine'
	);
</script>

<Dialog
	bind:open
	onOpenChange={(next) => {
		if (!next) {
			if (busy) open = true;
			else stopWatching();
		}
	}}
>
	<DialogContent
		onOpenAutoFocus={resetOnOpen}
		{onCloseAutoFocus}
		class="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-lg"
	>
		<DialogHeader>
			<DialogTitle text={title} />
			<DialogDescription class="[overflow-wrap:anywhere]">
				{#if stage === 'invitation'}Send it to the machine that will run this office.{:else if stage === 'refused'}An
					office on this instance needs this HQ's administrator.{:else}An office is another machine
					or instance that runs agents and keeps a copy of the records.{/if}
			</DialogDescription>
		</DialogHeader>

		{#if stage === 'invitation' && issued}
			<InvitationPanel {issued} ondone={() => (open = false)} />
		{:else if stage === 'refused'}
			<p class="text-sm/6 text-danger-text" role="alert">{error}</p>
			<DialogFooter>
				<Button type="button" variant="outline" class={mobileButton} onclick={() => (open = false)}
					>Close</Button
				>
				{#if canInvite}
					<Button type="button" class={mobileButton} onclick={inviteInstead}
						>Invite another machine</Button
					>
				{/if}
			</DialogFooter>
		{:else if stage === 'unchecked'}
			<p
				class="text-sm/6 text-danger-text [overflow-wrap:anywhere]"
				role="alert"
				data-testid="add-unchecked"
			>
				{error}
			</p>
			<DialogFooter>
				<Button type="button" variant="outline" class={mobileButton} onclick={() => (open = false)}
					>Close</Button
				>
				<Button
					type="button"
					class={mobileButton}
					onclick={() => {
						if (!operationId) return;
						error = undefined;
						stage = 'working';
						watch(operationId);
					}}>Check status</Button
				>
			</DialogFooter>
		{:else if stage === 'failed'}
			<p class="text-sm/6 text-danger-text [overflow-wrap:anywhere]" role="alert">{error}</p>
			<DialogFooter>
				<Button type="button" variant="outline" class={mobileButton} onclick={() => (open = false)}
					>Close</Button
				>
				<Button type="button" class={mobileButton} onclick={() => (stage = 'form')}
					>Try again</Button
				>
			</DialogFooter>
		{:else}
			<form class="grid gap-5" onsubmit={submit} novalidate>
				<div>
					<Label for="office-name" class="block text-sm/6 font-medium text-fg">Office name</Label>
					<div class="mt-2">
						<Input
							bind:ref={nameInput}
							id="office-name"
							bind:value={name}
							readonly={readOnly}
							autocomplete="off"
							aria-invalid={nameError ? true : undefined}
							aria-describedby={nameError ? 'office-name-error' : 'office-name-help'}
							class={inputClass}
						/>
					</div>
					{#if nameError}<p id="office-name-error" class={errorClass} role="alert">
							{nameError}
						</p>{:else}<p id="office-name-help" class={helpClass}>
							Unique within this organization. You can rename it later.
						</p>{/if}
				</div>
				{#if canAddOnInstance}
					<fieldset class="space-y-2" disabled={readOnly}>
						<legend class="text-sm/6 font-medium text-fg">Where it runs</legend>
						<label
							class="flex min-h-9 items-start gap-x-3 text-sm/6 text-fg-secondary max-[639px]:min-h-11"
						>
							<input
								type="radio"
								name="where"
								value="instance"
								bind:group={where}
								class="mt-1.5 size-4 accent-primary"
							/>
							<span
								><span class="block font-medium text-fg">On this instance</span><span
									class="block text-xs/5 text-fg-muted"
									>A new office on the machine that runs HQ.</span
								></span
							>
						</label>
						{#if canInvite}
							<label
								class="flex min-h-9 items-start gap-x-3 text-sm/6 text-fg-secondary max-[639px]:min-h-11"
							>
								<input
									type="radio"
									name="where"
									value="machine"
									bind:group={where}
									class="mt-1.5 size-4 accent-primary"
								/>
								<span
									><span class="block font-medium text-fg">On another machine</span><span
										class="block text-xs/5 text-fg-muted"
										>An invitation you send to it. You approve the join here.</span
									></span
								>
							</label>
						{/if}
					</fieldset>
				{/if}

				{#if stage === 'working' && progress}
					<ol class="space-y-1 text-sm/6" aria-label="Progress" data-testid="add-progress">
						{#each [['creating', 'Creating'], ['synchronizing', 'Synchronizing'], ['ready', 'Ready']] as [phase, label] (phase)}
							{@const order = ['creating', 'synchronizing', 'ready']}
							{@const at = order.indexOf(progress.phase)}
							{@const mine = order.indexOf(phase)}
							<li
								class={mine < at
									? 'text-fg-secondary'
									: mine === at
										? 'font-semibold text-fg'
										: 'text-fg-subtle'}
								aria-current={mine === at ? 'step' : undefined}
							>
								{label}{mine < at ? ' · done' : mine === at ? '…' : ''}
							</li>
						{/each}
					</ol>
					<p class="sr-only" role="status">
						{progress.phase === 'creating' ? 'Creating' : 'Synchronizing'}
					</p>
				{/if}
				{#if stage === 'waiting'}
					<div
						class="space-y-2 rounded-lg bg-surface-raised p-4 text-sm/6 text-fg-secondary outline-1 -outline-offset-1 outline-line"
						data-testid="add-waiting"
					>
						<p class="font-medium text-fg" role="status">
							{waitingText(progress?.waitingFor ?? resume?.waitingFor ?? [])}.
						</p>
						<p>
							{name} is added once the instance confirms it is safe. No agent is automatically stopped
							or restarted for this.
						</p>
					</div>
				{/if}
				{#if note}<p class="text-sm/6 text-fg-secondary" role="status" data-testid="add-note">
						{note}
					</p>{/if}
				{#if error}<p class="text-sm/6 text-danger-text" role="alert">{error}</p>{/if}

				<DialogFooter>
					{#if readOnly}
						<Button
							type="button"
							variant="outline"
							class={mobileButton}
							onclick={() => {
								stopWatching();
								open = false;
							}}>Close</Button
						>
						<Button
							type="button"
							class={mobileButton}
							aria-busy={busy}
							aria-disabled={busy}
							onclick={cancel}>{busy ? 'Cancelling…' : 'Cancel'}</Button
						>
					{:else}
						<Button
							type="button"
							variant="outline"
							class={mobileButton}
							disabled={busy}
							onclick={() => (open = false)}>Cancel</Button
						>
						<Button type="submit" class={mobileButton} aria-busy={busy} aria-disabled={busy}
							>{busy
								? where === 'machine'
									? 'Creating invitation…'
									: 'Adding…'
								: where === 'machine'
									? 'Create invitation'
									: 'Add office'}</Button
						>
					{/if}
				</DialogFooter>
			</form>
		{/if}
	</DialogContent>
</Dialog>
