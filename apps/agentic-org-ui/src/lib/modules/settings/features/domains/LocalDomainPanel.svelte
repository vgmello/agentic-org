<script lang="ts">
	import { onDestroy, onMount, tick } from 'svelte';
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
	let statusHeading = $state<HTMLHeadingElement | null>(null);
	let recheckButton = $state<HTMLButtonElement | null>(null);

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
	const canMutate = $derived(!knownNonAdmin && !isBusy);

	const statusBadge = $derived.by(() => {
		if (controller.swapCompleted) {
			return { label: 'Switched', cls: tone.ok };
		}
		if (controller.pollTimedOut) {
			return { label: 'Still switching', cls: tone.neutral };
		}
		switch (domainState) {
			case 'enabled':
				return { label: 'Active', cls: tone.ok };
			case 'transitioning':
				return { label: 'Switching…', cls: tone.info };
			case 'ready':
				return { label: 'Router ready', cls: tone.info };
			default:
				return { label: 'Setup required', cls: tone.neutral };
		}
	});

	function trackStatusHeading(node: HTMLHeadingElement) {
		statusHeading = node;
		return () => {
			if (statusHeading === node) statusHeading = null;
		};
	}

	function fallbackFocusTarget(): HTMLElement | null {
		return statusHeading ?? document.getElementById('shell-page-title');
	}

	async function preserveFocus(preferred?: HTMLElement | null) {
		await tick();
		if (
			typeof document === 'undefined' ||
			(document.activeElement !== null && document.activeElement !== document.body)
		) {
			return;
		}
		const candidate = preferred?.isConnected ? preferred : fallbackFocusTarget();
		candidate?.focus({ preventScroll: true });
	}

	onMount(async () => {
		await appSession.boot();
		await controller.load();
	});

	onDestroy(() => {
		controller.dispose();
	});

	async function handleRecheck() {
		const wasRecheckFocused =
			typeof document !== 'undefined' && document.activeElement === recheckButton;
		await controller.recheck();
		await preserveFocus(wasRecheckFocused ? recheckButton : undefined);
	}

	async function handleEnable() {
		if (!canMutate || !safeOrigin) return;
		await controller.enable();
		await preserveFocus();
	}

	function openDisableDialog() {
		controller.clearActionError();
		disableDialogOpen = true;
	}

	async function confirmDisable() {
		if (!canMutate) return;
		await controller.disable();
		if (!controller.actionError) {
			disableDialogOpen = false;
			await preserveFocus();
		}
	}
</script>

<div class="flex flex-col gap-6" data-testid="local-domain-panel">
	{#if controller.notAuthorized}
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
			onretry={handleRecheck}
			retrying={controller.rechecking}
			level={3}
			class="px-0 py-4"
		/>
	{:else if !view}
		<SkeletonRows label="local domain settings" rows={4} lines={2} />
	{:else}
		<section
			aria-labelledby="domains-hq-heading"
			class="flex flex-col gap-5 rounded-lg bg-surface-raised p-6 outline-1 -outline-offset-1 outline-line"
			data-testid="local-domain-status-card"
		>
			<div class="flex flex-wrap items-start justify-between gap-3">
				<div class="flex flex-col gap-1">
					<div class="flex items-center gap-2">
						<Globe class="size-4 text-fg-muted" aria-hidden="true" />
						<h3
							{@attach trackStatusHeading}
							id="domains-hq-heading"
							tabindex="-1"
							class="text-base/7 font-semibold text-fg focus:outline-none"
						>
							Local HTTPS domain
						</h3>
					</div>
					<p class="text-sm/6 text-fg-muted">
						{#if view.domain}
							Give this HQ a clean, browser-trusted local address on <span class="font-mono text-fg"
								>{view.domain}</span
							>.
						{:else}
							Give this HQ a clean, browser-trusted local HTTPS address.
						{/if}
					</p>
				</div>

				<div class="flex items-center gap-2">
					<StatusPill label={statusBadge.label} class={statusBadge.cls} />
					<Button
						bind:ref={recheckButton}
						type="button"
						variant="outline"
						size="sm"
						disabled={isBusy}
						aria-busy={controller.rechecking}
						onclick={handleRecheck}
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

			{#if knownNonAdmin}
				<p class="text-sm/6 text-fg-muted" data-testid="local-domain-readonly-note">
					Only the instance administrator can enable or disable the local domain for this HQ.
				</p>
			{/if}

			{#if controller.actionError && !disableDialogOpen}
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
			{:else if controller.pollTimedOut}
				<div
					role="status"
					data-testid="local-domain-poll-timeout"
					class="flex flex-col gap-2 rounded-md border-l-4 border-warning bg-surface-sunken p-4 text-sm/6 text-fg"
				>
					<p class="font-semibold text-fg">Still waiting for HQ to finish switching</p>
					<p class="text-fg-secondary">
						Automatic status checks stopped after several attempts. Select Re-check status above, or
						open the target address directly.
					</p>
					{#if controller.pendingTargetOrigin}
						<p class="flex flex-wrap items-center gap-1.5 text-xs/5 text-fg-muted">
							<span>Target address:</span>
							<Button
								href={controller.pendingTargetOrigin}
								target="_blank"
								rel="noopener noreferrer"
								variant="link"
								size="xs"
								class="h-auto px-0 font-mono text-fg"
							>
								<span>{controller.pendingTargetOrigin}</span>
							</Button>
						</p>
					{/if}
				</div>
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
					{#if controller.pendingTargetOrigin}
						<p class="flex flex-wrap items-center gap-1.5 text-xs/5 text-fg-muted">
							<span>Target address:</span>
							<Button
								href={controller.pendingTargetOrigin}
								target="_blank"
								rel="noopener noreferrer"
								variant="link"
								size="xs"
								class="h-auto px-0 font-mono text-fg"
							>
								<span>{controller.pendingTargetOrigin}</span>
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
						The shared machine router is already installed and trusted on this computer.
						{#if safeOrigin}
							Enabling <span class="font-mono text-fg">{safeOrigin}</span> for this HQ takes no administrator
							password and will not restart HQ.
						{:else}
							This HQ instance name cannot be mapped to a local domain right now. Review diagnostics
							below.
						{/if}
					</p>

					{#if safeActiveOrigin}
						<p class="text-xs/5 text-fg-muted">
							Currently served at <code class="font-mono text-fg">{safeActiveOrigin}</code>.
						</p>
					{/if}

					<div class="flex flex-wrap items-center gap-3">
						<Button
							type="button"
							disabled={!canMutate || !safeOrigin}
							aria-busy={controller.mutating === 'enable'}
							onclick={handleEnable}
							data-testid="enable-local-domain"
						>
							{controller.mutating === 'enable'
								? 'Enabling…'
								: safeOrigin
									? `Enable ${safeOrigin}`
									: 'Enable local domain'}
						</Button>
					</div>
				</div>
			{:else}
				<div class="flex flex-col gap-4" data-testid="local-domain-enabled">
					{#if view.origin}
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
					{/if}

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
								<span>Open {view.domain || 'local domain'}</span>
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
							disabled={!canMutate}
							onclick={openDisableDialog}
							data-testid="disable-local-domain"
						>
							Disable local domain
						</Button>
					</div>
				</div>
			{/if}

			{#if issues.length > 0}
				<div
					role="status"
					data-testid="local-domain-issues"
					class="rounded-md border-l-4 border-warning bg-surface-sunken p-3 text-sm/6 text-fg"
				>
					<p class="font-medium text-fg">Diagnostics</p>
					<ul class="mt-1 list-disc pl-5 text-xs/5 text-fg-secondary">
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
			error={controller.actionError}
			fallback={fallbackFocusTarget}
			onconfirm={confirmDisable}
		/>
	{/if}
</div>
