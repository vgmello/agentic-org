<!--
  @component
  Add a provider connection: Provider → Details → Review, driven by the `ProviderWizard` it is given (T-A328 slice
  P5). The wizard takes no credential and cannot verify, so there is no Authenticate or Verify step. Mount it in a
  {#key} that changes on each opening, with a new wizard each time; it disposes the wizard on unmount. `oncreated`
  runs once the office confirmed the connection.
-->
<script lang="ts">
	import { onDestroy } from 'svelte';
	import AlertTriangle from '@lucide/svelte/icons/alert-triangle';
	import {
		errorClass,
		helpClass,
		inputClass,
		mobileButton,
		selectClass
	} from '$lib/components/classes';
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
	import {
		PROVIDER_KINDS,
		SECRET_SLUG_ERROR,
		WIZARD_STEPS,
		type ProviderWizard,
		type WizardStep
	} from '../../provider-wizard.svelte';
	import { providerLabel } from './words';

	let {
		open = $bindable(false),
		wizard,
		oncreated
	}: { open: boolean; wizard: ProviderWizard; oncreated: () => void } = $props();

	const ids = $props.id();
	const STEP_WORD: Record<WizardStep, string> = {
		provider: 'Provider',
		details: 'Details',
		review: 'Review'
	};
	const busy = $derived(wizard.status === 'submitting');
	const last = $derived(wizard.step === 'review');

	onDestroy(() => wizard.dispose());

	function changeOpen(next: boolean) {
		if (!next && busy) open = true;
	}

	async function advance(event: SubmitEvent) {
		event.preventDefault();
		if (busy) return;
		if (!last) return void wizard.next();
		if (await wizard.submit()) {
			open = false;
			oncreated();
		}
	}
</script>

{#snippet field(
	name: 'name' | 'key' | 'subscriptionIdentity' | 'endpointUrl' | 'maxConcurrentTurns',
	label: string,
	help?: string,
	placeholder?: string
)}
	{@const secretWarning = name === 'key' && wizard.keyLooksLikeSecret}
	{@const fieldError = secretWarning ? undefined : wizard.fieldErrors[name]}
	{@const describedBy = secretWarning
		? `${ids}-${name}-secret-warning ${ids}-${name}-note`
		: `${ids}-${name}-note`}
	<div>
		<Label for="{ids}-{name}">{label}</Label>
		<Input
			id="{ids}-{name}"
			class="mt-2 {inputClass}"
			bind:value={wizard[name]}
			{placeholder}
			oninput={() => wizard.clearFieldError(name)}
			aria-invalid={secretWarning || fieldError ? true : undefined}
			aria-describedby={describedBy}
			autocomplete="off"
		/>
		{#if secretWarning}
			<div
				id="{ids}-{name}-secret-warning"
				role="alert"
				class="mt-2 flex items-start gap-2 rounded-md border border-[var(--tone-bad-ring)] bg-[var(--tone-bad-bg)] px-3 py-2 text-xs/5 font-medium text-danger-text [overflow-wrap:anywhere]"
			>
				<AlertTriangle class="mt-0.5 size-4 shrink-0" aria-hidden="true" />
				<span>{SECRET_SLUG_ERROR}</span>
			</div>
		{/if}
		<p id="{ids}-{name}-note" class={fieldError ? errorClass : helpClass}>
			{fieldError ?? help ?? ''}
		</p>
	</div>
{/snippet}

<Dialog bind:open onOpenChange={changeOpen}>
	<DialogContent
		class="max-h-[calc(100dvh-2rem)] grid-cols-[minmax(0,1fr)] overflow-y-auto max-[639px]:max-w-[calc(100%-1rem)] max-[639px]:p-4 sm:max-w-lg"
	>
		<form class="grid gap-6" onsubmit={advance} novalidate>
			<DialogHeader class="pr-8">
				<DialogTitle text="Add a provider connection" />
				<DialogDescription>
					Step {wizard.stepIndex + 1} of {WIZARD_STEPS.length}: {STEP_WORD[wizard.step]}. The
					runtime signs in on the office host; no credential is entered here.
				</DialogDescription>
			</DialogHeader>
			<fieldset disabled={busy} class="grid gap-4">
				<legend class="sr-only">{STEP_WORD[wizard.step]}</legend>
				{#if wizard.step === 'provider'}
					<div>
						<Label for="{ids}-kind">Provider</Label>
						<select
							id="{ids}-kind"
							class="mt-2 {selectClass}"
							bind:value={wizard.kind}
							aria-invalid={wizard.fieldErrors.kind ? true : undefined}
							aria-describedby="{ids}-kind-note"
						>
							<option value="">Choose a provider</option>
							{#each PROVIDER_KINDS as kind (kind.runtime)}
								<option value={kind.runtime}>{kind.label}</option>
							{/each}
						</select>
						<p id="{ids}-kind-note" class={wizard.fieldErrors.kind ? errorClass : helpClass}>
							{wizard.fieldErrors.kind ?? 'The CLI runtime this connection signs in to.'}
						</p>
					</div>
				{:else if wizard.step === 'details'}
					{@render field('name', 'Display name')}
					{@render field(
						'key',
						'Connection slug',
						'A short lowercase identifier (e.g. claude-api), unique in this organization — not an API key.',
						'e.g. claude-api'
					)}
					{@render field(
						'subscriptionIdentity',
						'Subscription identity',
						'The account the runtime signs in with on the office host.'
					)}
					{@render field('endpointUrl', 'Endpoint URL (optional)')}
					{@render field(
						'maxConcurrentTurns',
						'Most turns at once',
						'A whole number from 1 to 1000.'
					)}
				{:else}
					<dl class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 text-sm/6">
						<dt class="text-fg-muted">Provider</dt>
						<dd class="[overflow-wrap:anywhere]">{providerLabel(wizard.kind)}</dd>
						<dt class="text-fg-muted">Display name</dt>
						<dd class="[overflow-wrap:anywhere]">{wizard.name.trim()}</dd>
						<dt class="text-fg-muted">Connection slug</dt>
						<dd class="font-mono [overflow-wrap:anywhere]">{wizard.key.trim()}</dd>
						<dt class="text-fg-muted">Subscription identity</dt>
						<dd class="[overflow-wrap:anywhere]">{wizard.subscriptionIdentity.trim()}</dd>
						{#if wizard.endpointUrl.trim()}
							<dt class="text-fg-muted">Endpoint URL</dt>
							<dd class="[overflow-wrap:anywhere]">{wizard.endpointUrl.trim()}</dd>
						{/if}
						<dt class="text-fg-muted">Most turns at once</dt>
						<dd>{wizard.maxConcurrentTurns}</dd>
					</dl>
				{/if}
			</fieldset>
			{#if wizard.formError}
				<p role="alert" class="text-sm/6 text-danger-text [overflow-wrap:anywhere]">
					{wizard.formError}
				</p>
			{/if}
			<DialogFooter>
				<Button
					type="button"
					variant="outline"
					class={mobileButton}
					disabled={busy}
					onclick={() => (open = false)}>Cancel</Button
				>
				{#if wizard.canGoBack}
					<Button type="button" variant="outline" class={mobileButton} onclick={() => wizard.back()}
						>Back</Button
					>
				{/if}
				<Button type="submit" class="min-w-20 {mobileButton}" aria-busy={busy} aria-disabled={busy}
					>{last ? (busy ? 'Adding…' : 'Add connection') : 'Next'}</Button
				>
			</DialogFooter>
		</form>
	</DialogContent>
</Dialog>
