<script lang="ts">
	import CheckCircle2 from '@lucide/svelte/icons/check-circle-2';
	import CircleDashed from '@lucide/svelte/icons/circle-dashed';
	import ChevronRight from '@lucide/svelte/icons/chevron-right';
	import StatusPill from '$lib/components/StatusPill.svelte';
	import { tone } from '$lib/components/pills';
	import type { LocalDomainView } from '../../types';
	import { isRouterReady } from './domain-helpers';

	let { view }: { view: LocalDomainView } = $props();

	interface HealthRow {
		id: string;
		label: string;
		detail: string;
		ok: boolean;
		statusLabel: string;
	}

	const routerReady = $derived(isRouterReady(view));
	const dnsZoneLabel = $derived.by(() => {
		const d = view.domain;
		if (!d) return '*.agentic-org.internal';
		const dot = d.indexOf('.');
		return dot > 0 ? `*.${d.slice(dot + 1)}` : `*.${d}`;
	});

	const rows = $derived.by<HealthRow[]>(() => {
		const list: HealthRow[] = [
			{
				id: 'dns',
				label: 'Split-DNS resolver',
				detail: `Resolves ${dnsZoneLabel} locally on this machine.`,
				ok: view.os_dns_configured,
				statusLabel: view.os_dns_configured ? 'Configured' : 'Not configured'
			},
			{
				id: 'socket-activation',
				label: 'OS socket activation',
				detail: 'Starts the shared router on demand with zero idle overhead.',
				ok: view.os_socket_activation_installed && view.os_socket_activation_active,
				statusLabel:
					view.os_socket_activation_installed && view.os_socket_activation_active
						? 'Active'
						: view.os_socket_activation_installed
							? 'Installed (inactive)'
							: 'Not installed'
			},
			{
				id: 'router',
				label: 'Shared machine router',
				detail: 'Terminates HTTPS and routes each local HQ by subdomain.',
				ok: view.router_running,
				statusLabel: view.router_running ? 'Running' : 'Not running'
			},
			{
				id: 'ca',
				label: 'OS CA trust',
				detail: 'Browser trusts local HTTPS certificates issued on this machine.',
				ok: view.os_ca_trusted,
				statusLabel: view.os_ca_trusted ? 'Trusted' : 'Not trusted'
			},
			{
				id: 'route',
				label: 'HQ route registration',
				detail: view.domain
					? `Routes ${view.domain} to this HQ instance.`
					: 'Routes this HQ hostname to this HQ instance.',
				ok: view.route_registered,
				statusLabel: view.route_registered ? 'Registered' : 'Not registered'
			}
		];

		if (view.redirect_legacy_port !== undefined) {
			list.push({
				id: 'legacy-redirect',
				label: 'Legacy HTTP redirect',
				detail: `Redirects old http://127.0.0.1:${view.redirect_legacy_port} bookmarks to HTTPS.`,
				ok: true,
				statusLabel: `Port ${view.redirect_legacy_port}`
			});
		}

		return list;
	});

	const hasTechnicalDetails = $derived(
		Boolean(
			view.loopback_ip ||
			view.dns_port !== undefined ||
			view.ca_fingerprint ||
			view.leaf_fingerprint
		)
	);
</script>

<section
	aria-labelledby="domains-router-health-heading"
	class="flex flex-col gap-4 rounded-lg bg-surface-raised p-6 outline-1 -outline-offset-1 outline-line"
	data-testid="router-health-card"
>
	<div class="flex flex-wrap items-start justify-between gap-3">
		<div class="flex flex-col gap-1">
			<h3 id="domains-router-health-heading" class="text-base/7 font-semibold text-fg">
				Shared machine router
			</h3>
			<p class="text-sm/6 text-fg-muted">
				One machine-wide router serves every HQ on this computer over trusted local HTTPS.
			</p>
		</div>
		<StatusPill
			label={routerReady ? 'Router ready' : 'Setup required'}
			class={routerReady ? tone.ok : tone.neutral}
		/>
	</div>

	<ul role="list" class="divide-y divide-line-subtle rounded-md bg-surface-sunken/60 px-3">
		{#each rows as row (row.id)}
			<li
				class="flex flex-wrap items-center justify-between gap-3 py-3"
				data-testid="router-health-row-{row.id}"
			>
				<div class="flex min-w-0 items-start gap-2.5">
					{#if row.ok}
						<CheckCircle2 class="mt-0.5 size-4 shrink-0 text-success-text" aria-hidden="true" />
					{:else}
						<CircleDashed class="mt-0.5 size-4 shrink-0 text-fg-muted" aria-hidden="true" />
					{/if}
					<div class="min-w-0">
						<p class="text-sm/5 font-medium text-fg">{row.label}</p>
						<p class="text-xs/5 text-fg-muted">{row.detail}</p>
					</div>
				</div>
				<span
					class={['shrink-0 text-xs/5 font-medium', row.ok ? 'text-success-text' : 'text-fg-muted']}
				>
					{row.statusLabel}
				</span>
			</li>
		{/each}
	</ul>

	<details class="group rounded-md border border-line-subtle px-3.5 py-2.5">
		<summary
			class="flex cursor-pointer list-none items-center gap-2 text-sm/6 font-medium text-fg-secondary hover:text-fg focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus [&::-webkit-details-marker]:hidden"
		>
			<ChevronRight
				class="size-4 shrink-0 text-fg-muted transition-transform group-open:rotate-90 motion-reduce:transition-none"
				aria-hidden="true"
			/>
			<span>Technical details</span>
		</summary>

		<div class="mt-3 flex flex-col gap-3 border-t border-line-subtle pt-3 text-sm/6">
			{#if hasTechnicalDetails}
				<dl class="grid grid-cols-1 gap-2 sm:grid-cols-2">
					{#if view.loopback_ip}
						<div>
							<dt class="text-xs/5 text-fg-muted">Router loopback IP</dt>
							<dd class="font-mono text-xs/5 text-fg">{view.loopback_ip}</dd>
						</div>
					{/if}
					{#if view.dns_port !== undefined}
						<div>
							<dt class="text-xs/5 text-fg-muted">Split-DNS UDP port</dt>
							<dd class="font-mono text-xs/5 text-fg">{view.dns_port}</dd>
						</div>
					{/if}
					{#if view.ca_fingerprint}
						<div class="sm:col-span-2">
							<dt class="text-xs/5 text-fg-muted">Local CA SHA-256 fingerprint</dt>
							<dd class="font-mono text-xs/5 break-all text-fg">{view.ca_fingerprint}</dd>
						</div>
					{/if}
					{#if view.leaf_fingerprint}
						<div class="sm:col-span-2">
							<dt class="text-xs/5 text-fg-muted">Router TLS leaf SHA-256 fingerprint</dt>
							<dd class="font-mono text-xs/5 break-all text-fg">{view.leaf_fingerprint}</dd>
						</div>
					{/if}
				</dl>
			{/if}

			<p class="text-xs/5 text-fg-muted">
				To remove the shared machine router and OS trust settings completely across all HQs on this
				computer, run <code class="font-mono text-fg">agentic-org domain uninstall-router</code> in a
				terminal.
			</p>
		</div>
	</details>
</section>
