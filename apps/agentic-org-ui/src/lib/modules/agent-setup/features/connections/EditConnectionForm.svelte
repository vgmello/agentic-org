<!--
  @component
  Body of the provider connection details & management dialog (`T-A803` Slice 2A): read-only metadata
  (Connection slug, provider/runtime, auth mode, subscription identity, office readiness) plus, for owners
  (`mayManage`), editable display name, endpoint URL, concurrency cap, enabled toggle, archive/restore with
  inline confirmation, and 409 conflict reload recovery. Plain members receive read-only details only.
-->
<script lang="ts">
	import { tick } from 'svelte';
	import {
		dangerButton,
		errorClass,
		helpClass,
		inputClass,
		mobileButton
	} from '$lib/components/classes';
	import StatusPill from '$lib/components/StatusPill.svelte';
	import { tone } from '$lib/components/pills';
	import { Button } from '$lib/components/ui/button';
	import { DialogFooter } from '$lib/components/ui/dialog';
	import { Input } from '$lib/components/ui/input';
	import { Label } from '$lib/components/ui/label';
	import type { ConnectionEditor, EditConnectionField } from '../../connection-editor.svelte';
	import {
		authModeLabel,
		modelsText,
		officesText,
		overallStatus,
		providerLabel,
		readinessTone,
		readinessWord
	} from './words';

	let {
		editor,
		mayManage,
		onclose,
		onupdated,
		onreload
	}: {
		editor: ConnectionEditor;
		mayManage: boolean;
		onclose: () => void;
		onupdated: () => void;
		onreload: () => void;
	} = $props();

	const ids = $props.id();
	const TONE = { ok: tone.ok, owner: tone.owner, bad: tone.bad, neutral: tone.neutral } as const;
	const conn = $derived(editor.connection);
	const status = $derived(overallStatus(conn.offices));
	const busy = $derived(editor.busy);
	const runtimeTitle = $derived(providerLabel(conn.provider));

	let formEl: HTMLFormElement | null = null;
	let alertEl: HTMLElement | null = null;
	let archiveTriggerEl = $state<HTMLElement | null>(null);
	let cancelArchiveEl = $state<HTMLElement | null>(null);

	const bindForm = (el: HTMLFormElement) => {
		formEl = el;
		return () => {
			if (formEl === el) formEl = null;
		};
	};

	const bindAlert = (el: HTMLElement) => {
		alertEl = el;
		return () => {
			if (alertEl === el) alertEl = null;
		};
	};

	async function focusIssue() {
		await tick();
		const order: EditConnectionField[] = ['name', 'endpointUrl', 'maxConcurrentTurns', 'enabled'];
		const first = order.find((k) => Boolean(editor.fieldErrors[k]));
		if (first) {
			formEl?.querySelector<HTMLElement>(`#${CSS.escape(`${ids}-${first}`)}`)?.focus();
			return;
		}
		if (editor.formError) alertEl?.focus();
	}

	async function handleSave(event: SubmitEvent) {
		event.preventDefault();
		if (!mayManage || busy) return;
		const changed = editor.isDirty;
		if (await editor.save()) {
			onclose();
			if (changed) onupdated();
			return;
		}
		void focusIssue();
	}

	async function handleRequestArchive() {
		editor.requestArchive();
		await tick();
		cancelArchiveEl?.focus();
	}

	async function handleCancelArchive() {
		editor.cancelArchive();
		await tick();
		archiveTriggerEl?.focus();
	}

	async function handleArchive() {
		if (!mayManage || busy) return;
		if (await editor.archive()) {
			onclose();
			onupdated();
			return;
		}
		void focusIssue();
	}

	async function handleRestore() {
		if (!mayManage || busy) return;
		if (await editor.restore()) {
			onclose();
			onupdated();
			return;
		}
		void focusIssue();
	}

	function handleReload() {
		onclose();
		onreload();
	}
</script>

<section
	aria-label="Connection metadata"
	class="rounded-lg border border-line-subtle bg-surface-raised/60 p-3.5"
>
	<dl class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 text-sm/6">
		{#if !mayManage}
			<dt class="text-fg-muted">Display name</dt>
			<dd class="font-medium text-fg [overflow-wrap:anywhere]">{conn.displayName}</dd>
		{/if}
		<dt class="text-fg-muted">Connection slug</dt>
		<dd class="font-mono text-xs/6 text-fg [overflow-wrap:anywhere]" data-connection-slug>
			{conn.slug}
		</dd>
		<dt class="text-fg-muted">Provider / runtime</dt>
		<dd class="text-fg [overflow-wrap:anywhere]">
			{runtimeTitle}{#if conn.provider && runtimeTitle !== conn.provider}
				<span class="ml-1.5 font-mono text-xs text-fg-muted">({conn.provider})</span>
			{/if}
		</dd>
		<dt class="text-fg-muted">Auth mode</dt>
		<dd class="text-fg [overflow-wrap:anywhere]">{authModeLabel(conn.authMode)}</dd>
		{#if conn.subscriptionIdentity}
			<dt class="text-fg-muted">Subscription identity</dt>
			<dd class="text-fg [overflow-wrap:anywhere]">{conn.subscriptionIdentity}</dd>
		{/if}
		<dt class="text-fg-muted">Office readiness</dt>
		<dd class="flex flex-wrap items-center gap-2 text-fg">
			<StatusPill
				label={readinessWord(status)}
				class={TONE[readinessTone(status)]}
				data-dialog-readiness={status ?? 'unreported'}
			/>
			<span class="text-xs/5 text-fg-muted">
				{officesText(conn.offices)} · {modelsText(conn.discoveredModelCount)}
			</span>
		</dd>
		{#if !mayManage}
			<dt class="text-fg-muted">Status</dt>
			<dd class="text-fg">
				{conn.archived ? 'Archived' : conn.enabled ? 'Enabled' : 'Disabled'}
			</dd>
			{#if conn.endpointUrl}
				<dt class="text-fg-muted">Endpoint URL</dt>
				<dd class="font-mono text-xs/6 text-fg [overflow-wrap:anywhere]">
					{conn.endpointUrl}
				</dd>
			{/if}
			<dt class="text-fg-muted">Most turns at once</dt>
			<dd class="text-fg">{conn.maxConcurrentTurns}</dd>
		{/if}
	</dl>
</section>

{#if mayManage}
	<form class="grid gap-5" onsubmit={handleSave} novalidate {@attach bindForm}>
		<fieldset disabled={busy} class="grid gap-4">
			<legend class="sr-only">Connection settings</legend>

			<div>
				<Label for="{ids}-name">Display name</Label>
				<Input
					id="{ids}-name"
					class="mt-2 {inputClass}"
					bind:value={editor.name}
					aria-invalid={editor.fieldErrors.name ? true : undefined}
					aria-describedby="{ids}-name-note"
					autocomplete="off"
				/>
				<p id="{ids}-name-note" class={editor.fieldErrors.name ? errorClass : helpClass}>
					{editor.fieldErrors.name ?? 'Shown across organization settings and model profiles.'}
				</p>
			</div>

			<div>
				<Label for="{ids}-endpointUrl">Endpoint URL (optional)</Label>
				<Input
					id="{ids}-endpointUrl"
					class="mt-2 font-mono {inputClass}"
					bind:value={editor.endpointUrl}
					aria-invalid={editor.fieldErrors.endpointUrl ? true : undefined}
					aria-describedby="{ids}-endpointUrl-note"
					autocomplete="off"
					spellcheck={false}
					placeholder="https://api.example.com/v1"
				/>
				<p
					id="{ids}-endpointUrl-note"
					class={editor.fieldErrors.endpointUrl ? errorClass : helpClass}
				>
					{editor.fieldErrors.endpointUrl ??
						'Optional https:// or local http:// endpoint. Clear to remove.'}
				</p>
			</div>

			<div>
				<Label for="{ids}-maxConcurrentTurns">Most turns at once</Label>
				<Input
					id="{ids}-maxConcurrentTurns"
					class="mt-2 {inputClass}"
					bind:value={editor.maxConcurrentTurns}
					inputmode="numeric"
					aria-invalid={editor.fieldErrors.maxConcurrentTurns ? true : undefined}
					aria-describedby="{ids}-maxConcurrentTurns-note"
					autocomplete="off"
				/>
				<p
					id="{ids}-maxConcurrentTurns-note"
					class={editor.fieldErrors.maxConcurrentTurns ? errorClass : helpClass}
				>
					{editor.fieldErrors.maxConcurrentTurns ?? 'A whole number from 1 to 1000.'}
				</p>
			</div>

			<div>
				<label
					class="flex min-h-11 cursor-pointer items-start gap-3 rounded-lg border border-line bg-surface-raised/40 px-3.5 py-2.5 has-disabled:cursor-not-allowed has-disabled:opacity-60"
				>
					<input
						id="{ids}-enabled"
						type="checkbox"
						class="mt-1 size-4 shrink-0 accent-primary focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus"
						bind:checked={editor.enabled}
						disabled={busy || conn.archived}
						aria-invalid={editor.fieldErrors.enabled ? true : undefined}
						aria-describedby={editor.fieldErrors.enabled
							? `${ids}-enabled-note ${ids}-enabled-error`
							: `${ids}-enabled-note`}
					/>
					<span class="min-w-0">
						<span class="block text-sm/6 font-medium text-fg">
							{editor.enabled && !conn.archived ? 'Enabled' : 'Disabled'}
						</span>
						<span id="{ids}-enabled-note" class="block text-xs/5 text-fg-muted">
							{#if conn.archived}
								Archived connections stay disabled until restored.
							{:else if editor.enabled}
								Offices can route agent turns through this connection.
							{:else}
								Disabled — agents cannot start new turns using this connection.
							{/if}
						</span>
					</span>
				</label>
				{#if editor.fieldErrors.enabled}
					<p id="{ids}-enabled-error" class={errorClass}>{editor.fieldErrors.enabled}</p>
				{/if}
			</div>
		</fieldset>

		{#if editor.formError}
			<div
				role="alert"
				tabindex="-1"
				{@attach bindAlert}
				class="rounded-lg border border-danger-emphasis/30 bg-danger-emphasis/10 p-3 text-sm/6 focus:outline-hidden"
			>
				<p class="text-danger-text [overflow-wrap:anywhere]">{editor.formError}</p>
				{#if editor.conflict}
					<div class="mt-2.5">
						<Button
							type="button"
							variant="outline"
							size="sm"
							class={mobileButton}
							onclick={handleReload}
						>
							Reload connections
						</Button>
					</div>
				{/if}
			</div>
		{/if}

		<div class="border-t border-line-subtle pt-4">
			{#if conn.archived}
				<div class="flex flex-wrap items-center justify-between gap-3">
					<p class="text-xs/5 text-fg-muted">
						This connection is archived. Restore it to make it available again.
					</p>
					<Button
						type="button"
						variant="outline"
						class={mobileButton}
						aria-disabled={busy}
						aria-busy={editor.activeAction === 'restore'}
						onclick={handleRestore}
					>
						{editor.activeAction === 'restore' ? 'Restoring…' : 'Restore connection'}
					</Button>
				</div>
			{:else if editor.confirmingArchive}
				<div
					class="rounded-lg border border-danger-emphasis/30 bg-danger-emphasis/5 p-3"
					data-archive-confirm
				>
					<p class="text-sm/6 font-medium text-fg">Archive {conn.displayName}?</p>
					<p class="mt-1 text-xs/5 text-fg-muted">
						Archiving disables this connection and hides it unless “Show archived” is turned on.
						Connections still referenced by active model profiles cannot be archived.
					</p>
					<div class="mt-3 flex flex-wrap justify-end gap-2">
						<Button
							type="button"
							variant="outline"
							size="sm"
							class={mobileButton}
							disabled={busy}
							bind:ref={cancelArchiveEl}
							onclick={handleCancelArchive}
						>
							Keep connection
						</Button>
						<Button
							type="button"
							size="sm"
							class="{dangerButton} {mobileButton}"
							aria-disabled={busy}
							aria-busy={editor.activeAction === 'archive'}
							onclick={handleArchive}
						>
							{editor.activeAction === 'archive' ? 'Archiving…' : 'Confirm archive'}
						</Button>
					</div>
				</div>
			{:else}
				<div class="flex flex-wrap items-center justify-between gap-3">
					<p class="text-xs/5 text-fg-muted">
						Archive this connection when it is no longer used by any active model profile.
					</p>
					<Button
						type="button"
						variant="outline"
						class="border-danger-emphasis/30 text-danger-text hover:bg-danger-emphasis/10 {mobileButton}"
						disabled={busy}
						bind:ref={archiveTriggerEl}
						onclick={handleRequestArchive}
					>
						Archive connection
					</Button>
				</div>
			{/if}
		</div>

		<DialogFooter>
			<Button type="button" variant="outline" class={mobileButton} disabled={busy} onclick={onclose}
				>Cancel</Button
			>
			<Button
				type="submit"
				class="min-w-28 {mobileButton}"
				aria-busy={editor.activeAction === 'save'}
				aria-disabled={busy}
			>
				{editor.activeAction === 'save' ? 'Saving…' : 'Save changes'}
			</Button>
		</DialogFooter>
	</form>
{:else}
	<DialogFooter>
		<Button type="button" variant="outline" class={mobileButton} onclick={onclose}>Close</Button>
	</DialogFooter>
{/if}
