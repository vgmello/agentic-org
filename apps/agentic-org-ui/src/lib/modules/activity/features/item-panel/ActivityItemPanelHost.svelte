<!--
  @component
  Opens Activity's task links in the item panel (T-A324 slice A3) instead of leaving the page. `?item=<task key>`
  is the state: a plain click on a `/work/<key>` link inside pushes it (so Back closes), and a reload reopens it.
  Links keep their real href for new-tab and modified clicks. Only this click handling is eager; the panel, its
  controller and closing load once `?item=` is present.
-->
<script lang="ts">
	import type { Component, Snippet } from 'svelte';
	import { afterNavigate, goto } from '$app/navigation';
	import { base, resolve } from '$app/paths';
	import { page } from '$app/state';
	import ErrorState from '$lib/components/ErrorState.svelte';
	import type { ItemPanelOpening } from './item-panel-opening';

	let { organizationId, children }: { organizationId: string; children: Snippet } = $props();

	let Panel = $state.raw<Component<{ organizationId: string; opening: ItemPanelOpening }>>();
	let failed = $state(false);
	const opening: ItemPanelOpening = { pushed: false, opener: null };

	function load() {
		failed = false;
		import('./load-panel')
			.then((m) => m.loadPanel())
			.then(
				(m) => (Panel = m.default),
				() => (failed = true)
			);
	}
	afterNavigate(({ to }) => {
		if (!to?.url.searchParams.has('item')) failed = false;
		else if (!Panel) load();
	});

	function delegate(node: HTMLElement) {
		const onclick = (event: MouseEvent) => {
			const link = (event.target as Element).closest('a');
			const prefix = `${base}/work/`;
			if (event.defaultPrevented || event.button || event.metaKey || event.ctrlKey) return;
			if (event.shiftKey || event.altKey || !link || link.target || link.origin !== location.origin)
				return;
			const ref = decodeURIComponent(link.pathname.slice(prefix.length));
			if (!link.pathname.startsWith(prefix) || !ref || ref.includes('/')) return;
			event.preventDefault();
			opening.pushed = true;
			opening.opener = link;
			const url = new URL(page.url);
			url.searchParams.set('item', ref);
			void goto(resolve(`${url.pathname.slice(base.length)}${url.search}` as '/activity'), {
				keepFocus: true,
				noScroll: true
			});
		};
		node.addEventListener('click', onclick);
		return () => node.removeEventListener('click', onclick);
	}
</script>

<div class="contents" {@attach delegate}>
	{#if failed}
		<ErrorState title="Couldn't open this task" onretry={load} />
	{/if}
	{@render children()}
</div>

{#if Panel}
	<Panel {organizationId} {opening} />
{/if}
