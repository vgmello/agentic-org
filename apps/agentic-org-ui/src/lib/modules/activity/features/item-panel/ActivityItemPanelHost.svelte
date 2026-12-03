<!--
  @component
  Opens Activity's task links in the item panel (T-A324 slice A3) instead of leaving the page. `?item=<task key>`
  is the state: a plain click on a `/work/<key>` link inside pushes it (so Back closes), closing goes back or
  removes it, and a reload reopens it. The links keep their real href for new-tab and modified clicks. The panel
  is imported on first use so Activity's first paint does not carry it.
-->
<script lang="ts">
	import { onDestroy, type Snippet } from 'svelte';
	import { afterNavigate, goto } from '$app/navigation';
	import { base, resolve } from '$app/paths';
	import { page } from '$app/state';
	import { ItemPanelController } from './item-panel.svelte';

	let { organizationId, children }: { organizationId: string; children: Snippet } = $props();

	const controller = new ItemPanelController({ organizationId: () => organizationId });
	onDestroy(() => controller.dispose());

	const key = $derived(page.url.searchParams.get('item'));

	// Stays true after first use so the panel's close runs (focus return) when the key goes.
	let used = $state(page.url.searchParams.has('item'));
	// True while the open entry is one we pushed, so closing can pop it.
	let pushed = false;
	// Back resets focus to the body after the Sheet returns it, so the opener is focused again once the key is gone.
	let opener: HTMLElement | null = null;
	// Runs on mount too, so a reload with `?item=` loads it.
	afterNavigate(({ to }) => {
		controller.open(to?.url.searchParams.get('item') ?? null);
		if (to?.url.searchParams.has('item') || !opener) return;
		if (opener.isConnected) opener.focus();
		opener = null;
	});

	function navigate(url: URL, replaceState: boolean) {
		void goto(resolve(`${url.pathname.slice(base.length)}${url.search}` as '/activity'), {
			replaceState,
			keepFocus: true,
			noScroll: true
		});
	}

	function delegate(node: HTMLElement) {
		node.addEventListener('click', intercept);
		return () => node.removeEventListener('click', intercept);
	}

	function intercept(event: MouseEvent) {
		if (event.defaultPrevented || event.button !== 0) return;
		if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
		const link = (event.target as Element | null)?.closest('a[href]');
		if (!(link instanceof HTMLAnchorElement) || link.target) return;
		const url = new URL(link.href);
		const prefix = `${base}/work/`;
		if (url.origin !== location.origin || !url.pathname.startsWith(prefix)) return;
		const ref = decodeURIComponent(url.pathname.slice(prefix.length));
		if (!ref || ref.includes('/')) return;
		event.preventDefault();
		const next = new URL(page.url);
		next.searchParams.set('item', ref);
		pushed = true;
		opener = link;
		used = true;
		navigate(next, false);
	}

	function close() {
		if (pushed) {
			pushed = false;
			history.back();
			return;
		}
		const next = new URL(page.url);
		next.searchParams.delete('item');
		navigate(next, true);
	}

	function retry() {
		controller.open(null);
		controller.open(key);
	}
</script>

<!-- Delegates link activation; the links keep their own keyboard behaviour. -->
<div class="contents" {@attach delegate}>
	{@render children()}
</div>

{#if used}
	{#await import('./ActivityItemPanel.svelte') then { default: Panel }}
		<Panel open={key !== null} panel={controller.state} onclose={close} onretry={retry} />
	{/await}
{/if}
