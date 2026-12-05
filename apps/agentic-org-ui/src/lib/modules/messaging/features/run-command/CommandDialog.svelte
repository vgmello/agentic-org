<script lang="ts">
	import { onDestroy } from 'svelte';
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
	import { Badge } from '$lib/components/ui/badge';
	import { toAppError } from '$lib/proto';
	import type { CommandForm } from '$lib/modules/messaging/commands';

	/** Slash command & "Turn into…" dialog (CHAT-9 / T-A774): executes live commands via `onexecute` and fails closed on error. */
	let {
		open = $bindable(false),
		form,
		onexecute,
		ondone,
		returnFocus
	}: {
		returnFocus?: () => void;
		open: boolean;
		form: CommandForm | undefined;
		onexecute?: (form: CommandForm, values: Record<string, string>) => Promise<string>;
		ondone: (message: string) => void;
	} = $props();

	let values = $state<Record<string, string>>({});
	let touched = $state(false);
	let busy = $state(false);
	let submitError = $state<string | undefined>();
	let mounted = true;
	let openEpoch = 0;

	onDestroy(() => {
		mounted = false;
		openEpoch += 1;
	});

	function resetOnOpen() {
		openEpoch += 1;
		if (!form) return;
		values = Object.fromEntries(form.fields.map((f) => [f.id, f.value]));
		touched = false;
		busy = false;
		submitError = undefined;
	}

	/** Navigation uses the same busy guard as the dialog's own dismissal controls. */
	export function dismiss() {
		if (!busy) open = false;
	}

	const missing = $derived(
		form?.fields.filter((f) => f.required && (values[f.id] ?? '').trim() === '') ?? []
	);

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		if (busy) return;
		touched = true;
		submitError = undefined;
		if (!form || missing.length) return;
		const currentForm = form;
		const snapshotValues = { ...values };
		if (currentForm.live) {
			if (!onexecute) {
				submitError = 'This command is unavailable right now.';
				return;
			}
			const epoch = openEpoch;
			busy = true;
			try {
				const message = await onexecute(currentForm, snapshotValues);
				if (!mounted || epoch !== openEpoch) return;
				open = false;
				ondone(message);
			} catch (err) {
				if (!mounted || epoch !== openEpoch) return;
				submitError = toAppError(err).message || 'Could not complete the command.';
			} finally {
				if (mounted && epoch === openEpoch) busy = false;
			}
			return;
		}
		const message = currentForm.done(snapshotValues);
		open = false;
		ondone(message);
	}
</script>

<Dialog bind:open onOpenChange={(next) => !next && busy && (open = true)}>
	<DialogContent
		onOpenAutoFocus={resetOnOpen}
		onCloseAutoFocus={(event) => {
			if (returnFocus) {
				event.preventDefault();
				returnFocus();
			}
		}}
		class="sm:max-w-lg max-[640px]:max-h-[100dvh] max-[640px]:max-w-none max-[640px]:overflow-y-auto"
	>
		{#if form}
			<DialogHeader>
				<DialogTitle text={form.title} />
				<DialogDescription>
					{form.description}
					{#if !form.live}
						<Badge variant="secondary" class="ml-1">Sample data</Badge>
					{/if}
				</DialogDescription>
			</DialogHeader>
			<form class="space-y-4" onsubmit={(e) => void submit(e)} novalidate>
				{#if submitError}
					<p
						class="rounded-md border border-danger/40 bg-danger/10 px-3 py-2 text-sm/6 text-danger"
						role="alert"
						data-testid="command-error"
					>
						{submitError}
					</p>
				{/if}
				{#each form.fields as f (f.id)}
					{#if f.kind === 'checkbox'}
						<label class="flex items-start gap-2.5 text-sm/6 text-fg">
							<input
								id="cmd-{f.id}"
								type="checkbox"
								checked={values[f.id] === 'true'}
								disabled={busy}
								onchange={(event) =>
									(values[f.id] = event.currentTarget.checked ? 'true' : 'false')}
								class="mt-1 size-4 accent-primary"
							/>
							<span>{f.label}</span>
						</label>
					{:else}
						<div class="space-y-2">
							<Label for="cmd-{f.id}"
								>{f.label}{#if !f.required}<span class="ml-1 font-normal text-fg-muted"
										>(optional)</span
									>{/if}</Label
							>
							{#if f.kind === 'text'}
								<Input
									id="cmd-{f.id}"
									bind:value={values[f.id]}
									placeholder={f.placeholder}
									disabled={busy}
									autocomplete="off"
									aria-invalid={touched && missing.includes(f) ? true : undefined}
								/>
							{:else if f.kind === 'textarea'}
								<textarea
									id="cmd-{f.id}"
									bind:value={values[f.id]}
									placeholder={f.placeholder}
									disabled={busy}
									rows="4"
									aria-invalid={touched && missing.includes(f) ? true : undefined}
									class="w-full rounded-md bg-surface px-3 py-2 text-sm/6 text-fg outline-1 -outline-offset-1 outline-line placeholder:text-fg-subtle focus-visible:outline-2 focus-visible:outline-focus disabled:opacity-60"
								></textarea>
							{:else}
								<select
									id="cmd-{f.id}"
									bind:value={values[f.id]}
									disabled={busy}
									class="w-full rounded-md bg-surface px-2 py-2 text-sm/6 text-fg outline-1 -outline-offset-1 outline-line focus-visible:outline-2 focus-visible:outline-focus disabled:opacity-60"
								>
									{#each f.options ?? [] as o (o.value)}<option value={o.value}>{o.label}</option
										>{/each}
								</select>
							{/if}
							{#if touched && missing.includes(f)}<p class="text-sm/6 text-danger" role="alert">
									{f.label} is needed.
								</p>{/if}
						</div>
					{/if}
				{/each}
				<DialogFooter>
					<Button type="button" variant="outline" disabled={busy} onclick={() => (open = false)}
						>Cancel</Button
					>
					<Button type="submit" disabled={busy} aria-busy={busy || undefined}>
						{busy ? 'Sending…' : form.submit}
					</Button>
				</DialogFooter>
			</form>
		{/if}
	</DialogContent>
</Dialog>
