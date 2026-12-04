<script lang="ts">
	import { onDestroy, onMount } from 'svelte';
	import ExternalLink from '@lucide/svelte/icons/external-link';
	import Globe from '@lucide/svelte/icons/globe';
	import RefreshCw from '@lucide/svelte/icons/refresh-cw';
	import ShieldAlert from '@lucide/svelte/icons/shield-alert';
	import { Button } from '$lib/components/ui/button';
	import * as Alert from '$lib/components/ui/alert';
	import ErrorState from '$lib/components/ErrorState.svelte';
	import SkeletonRows from '$lib/components/SkeletonRows.svelte';
	import StatusPill from '$lib/components/StatusPill.svelte';
	import { tone } from '$lib/components/pills';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import CopyCommandBox from './CopyCommandBox.svelte';
	import DisableDomainDialog from './DisableDomainDialog.svelte';
	import RouterHealthCard from './RouterHealthCard.svelte';
	import { dedupeIssues, safeLocalDomainUrl } from './domain-helpers';
	import { createLocalDomainController } from './local-domain-controller.svelte';

	const controller = createLocalDomainController();

	let disableDialogOpen = $state(false);

	const session = $derived(
		appSession.state.kind === 'signed-in' ? appSession.state.session : undefined
	);
	const knownNonAdmin = $derived(Boolean(session && !session.admin));
	const view = $derived(controller.view);
	const domainState = $derived(controller.domainState);
	const safeOrigin = $derived(safeLocalDomainUrl(view?.origin));
	const safeSwitcherUrl = $derived(safeLocalDomainUrl(view?.switcher_url));
	const safeActiveOrigin = $derived(safeLocalDomainUrl(view?.active_origin));
	const fallbackCommand = $derived(view?.headless_fallback_command ?? 'agentic-org domain enable');
	const issues = $derived(view ? dedupeIssues(view.last_error, view.issues) : []);
	const isBusy = $derived(controller.rechecking || controller.mutating !== null);

	const statusBadge = $derived.by(() => {
		if (controller.swapCompleted) {
			return { label: 'Switched', cls: tone.ok };
		}
		switch (domainState) {
			case 'enabled':
				return { label: 'Active', cls: tone.ok };
			case 'transitioning':
				return { label: 'Switching…', cls: tone.info };
			case 'ready':
				return { label: 'Router ready', cls: tone.info };
			default:
				return { label: 'Setup required', cls: tone.owner };
		}
	});

	onMount(async () => {
		await appSession.boot();
		if (appSession.state.kind === 'signed-in' && !appSession.state.session.admin) {
			return;
		}
		await controller.load();
	});

	onDestroy(() => {
		controller.dispose();
	});

	async function confirmDisable() {
		await controller.disable();
		if (!controller.actionError) {
			disableDialogOpen = false;
		}
	}
</script>

<div class="flex flex-col gap-6" data-testid="local-domain-panel">
	{#if knownNonAdmin || controller.notAuthorized}
		<section
			aria-labelledby="domains-readonly-heading"
			class="flex flex-col gap-2 rounded-lg bg-surface-raised p-6 outline-1 -outline-offset-1 outline-line"
			data-testid="local-domain-non-admin"
		>
			<div class="flex items-center gap-2">
				<ShieldAlert class="size-4 text-fg-muted" aria-hidden="true" />
				<h3 id="domains-readonly-heading" class="text-base/7 font-semibold text-fg">
					Administrator access required
				</h3>
			</div>
			<p class="text-sm/6 text-fg-secondary">
				Only the instance administrator can inspect or change local domain settings for this HQ.
			</p>
		</section>
	{:else if controller.loadError && !view}
		<ErrorState
			title="Couldn't load local domain status"
			message={controller.loadError}
			onretry={() => controller.recheck()}
			retrying={controller.rechecking}
			level={3}
			class="px-0 py-4"
		/>
	{:else if controller.loading && !view}
		<SkeletonRows label="local domain settings" rows={4} lines={2} />
	{:else if view}
		<section
			aria-labelledby="domains-hq-heading"
			class="flex flex-col gap-5 rounded-lg bg-surface-raised p-6 outline-1 -outline-offset-1 outline-line"
			data-testid="local-domain-status-card"
		>
			<div class="flex flex-wrap items-start justify-between gap-3">
				<div class="flex flex-col gap-1">
					<div class="flex items-center gap-2">
						<Globe class="size-4 text-fg-muted" aria-hidden="true" />
						<h3 id="domains-hq-heading" class="text-base/7 font-semibold text-fg">
							Local HTTPS domain
						</h3>
					</div>
					<p class="text-sm/6 text-fg-muted">
						Give this HQ a clean, browser-trusted local address on <span class="font-mono text-fg"
							>{view.domain}</span
						>.
					</p>
				</div>

				<div class="flex items-center gap-2">
					<StatusPill label={statusBadge.label} class={statusBadge.cls} />
					<Button
						type="button"
						variant="outline"
						size="sm"
						disabled={isBusy}
						aria-busy={controller.rechecking}
						onclick={() => controller.recheck()}
						data-testid="recheck-domain-status"
					>
						<RefreshCw
							class={[
								'size-3.5',
								controller.rechecking && 'animate-spin motion-reduce:animate-none'
							]}
							aria-hidden="true"
						/>
						<span>{controller.rechecking ? 'Checking…' : 'Re-check status'}</span>
					</Button>
				</div>
			</div>

			{#if controller.actionError}
				<div
					role="alert"
					data-testid="local-domain-action-error"
					class="border-l-4 border-danger bg-danger-emphasis/10 p-3 text-sm/6 text-danger-text-strong"
				>
					<p>{controller.actionError}</p>
				</div>
			{/if}

			{#if view.last_error}
				<div
					role="alert"
					data-testid="local-domain-last-error"
					class="border-l-4 border-danger bg-danger-emphasis/10 p-3 text-sm/6 text-danger-text-strong"
				>
					<p>{view.last_error}</p>
				</div>
			{/if}

			{#if controller.swapCompleted}
				<Alert.Root data-testid="local-domain-swap-completed">
					<Alert.Title>
						{controller.swapCompleted.action === 'enable'
							? 'Local HTTPS domain enabled'
							: 'Returned to loopback HTTP'}
					</Alert.Title>
					<Alert.Description>
						<p class="text-sm/6 text-fg-secondary">
							HQ finished switching its browser listener. Open this HQ at its updated address:
						</p>
						{#if controller.swapCompleted.targetOrigin}
							<p class="mt-2">
								<Button
									href={controller.swapCompleted.targetOrigin}
									rel="noopener noreferrer"
									variant="link"
									size="sm"
									class="h-auto px-0 font-mono text-fg"
								>
									<span>{controller.swapCompleted.targetOrigin}</span>
									<ExternalLink class="size-3.5" aria-hidden="true" />
								</Button>
							</p>
						{/if}
					</Alert.Description>
				</Alert.Root>
			{:else if domainState === 'transitioning'}
				<div
					role="status"
					data-testid="local-domain-transitioning"
					class="flex flex-col gap-2 rounded-md bg-info/10 p-4 text-sm/6 text-fg ring-1 ring-info/25"
				>
					<p class="font-semibold text-info-text">Switching HQ browser listener…</p>
					<p class="text-fg-secondary">
						This page is checking status automatically. No restart or administrator prompt is
						needed.
					</p>
					{#if safeOrigin}
						<p class="flex flex-wrap items-center gap-1.5 text-xs/5 text-fg-muted">
							<span>Target address:</span>
							<Button
								href={safeOrigin}
								target="_blank"
								rel="noopener noreferrer"
								variant="link"
								size="xs"
								class="h-auto px-0 font-mono text-fg"
							>
								<span>{safeOrigin}</span>
							</Button>
						</p>
					{/if}
				</div>
			{:else if domainState === 'not_installed'}
				<div class="flex flex-col gap-3" data-testid="local-domain-not-installed">
					<p class="text-sm/6 text-fg-secondary">
						Install the shared machine router once from a terminal. Your computer will ask for
						administrator approval once to configure local split-DNS, socket activation, and OS
						trust for every HQ on this machine.
					</p>
					<CopyCommandBox
						value={fallbackCommand}
						label="Copy setup command"
						copiedAnnouncement="Setup command copied"
						testId="local-domain-setup-command"
					/>
					<p class="text-xs/5 text-fg-muted">
						After running the command, select <span class="font-medium text-fg"
							>Re-check status</span
						> above.
					</p>
				</div>
			{:else if domainState === 'ready'}
				<div class="flex flex-col gap-4" data-testid="local-domain-ready">
					<p class="text-sm/6 text-fg-secondary">
						The shared machine router is already installed and trusted on this computer. Enabling
						<span class="font-mono text-fg">{view.origin}</span> for this HQ takes no administrator password
						and will not restart HQ.
					</p>

					{#if safeActiveOrigin}
						<p class="text-xs/5 text-fg-muted">
							Currently served at <code class="font-mono text-fg">{safeActiveOrigin}</code>.
						</p>
					{/if}

					<div class="flex flex-wrap items-center gap-3">
						<Button
							type="button"
							disabled={isBusy}
							aria-busy={controller.mutating === 'enable'}
							onclick={() => controller.enable()}
							data-testid="enable-local-domain"
						>
							{controller.mutating === 'enable' ? 'Enabling…' : `Enable ${view.origin}`}
						</Button>
					</div>
				</div>
			{:else}
				<div class="flex flex-col gap-4" data-testid="local-domain-enabled">
					<div class="flex flex-col gap-2">
						<p class="text-xs/5 font-medium tracking-wide text-fg-muted uppercase">
							Active HQ address
						</p>
						<CopyCommandBox
							value={view.origin}
							label="Copy HQ address"
							copiedAnnouncement="HQ address copied"
							testId="local-domain-origin-copy"
						/>
					</div>

					<div class="flex flex-wrap items-center gap-3">
						{#if safeOrigin}
							<Button
								href={safeOrigin}
								target="_blank"
								rel="noopener noreferrer"
								variant="outline"
								size="sm"
								data-testid="open-local-domain"
							>
								<span>Open {view.domain}</span>
								<ExternalLink class="size-3.5" aria-hidden="true" />
							</Button>
						{/if}

						{#if safeSwitcherUrl}
							<Button
								href={safeSwitcherUrl}
								target="_blank"
								rel="noopener noreferrer"
								variant="outline"
								size="sm"
								data-testid="open-hq-switcher"
							>
								<span>Machine HQ Switcher</span>
								<ExternalLink class="size-3.5" aria-hidden="true" />
							</Button>
						{/if}

						<Button
							type="button"
							variant="outline"
							size="sm"
							disabled={isBusy}
							onclick={() => (disableDialogOpen = true)}
							data-testid="disable-local-domain"
						>
							Disable local domain
						</Button>
					</div>
				</div>
			{/if}

			{#if issues.length > 0 && domainState !== 'not_installed'}
				<div
					role="status"
					data-testid="local-domain-issues"
					class="rounded-md bg-warning/10 p-3 text-sm/6 text-warning-text-strong ring-1 ring-warning/30"
				>
					<p class="font-medium">Diagnostics</p>
					<ul class="mt-1 list-disc pl-5 text-xs/5">
						{#each issues as issue (issue)}
							<li>{issue}</li>
						{/each}
					</ul>
				</div>
			{/if}
		</section>

		<RouterHealthCard {view} />

		<DisableDomainDialog
			bind:open={disableDialogOpen}
			domain={view.domain}
			busy={controller.mutating === 'disable'}
			onconfirm={confirmDisable}
		/>
	{/if}
</div>
