<!--
  @component
  The Organization overview (prototype v6 pages/organization.js): owner and headquarters, the four count
  tiles and the teams list, from the shell's snapshot and offices. Nothing here fetches.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import DescriptionList from '$lib/components/DescriptionList.svelte';
	import DividedRow from '$lib/components/DividedRow.svelte';
	import EmptyState from '$lib/components/EmptyState.svelte';
	import SectionHead from '$lib/components/SectionHead.svelte';
	import StatTile from '$lib/components/StatTile.svelte';
	import type { OfficeInfo, OrgSnapshot } from '$lib/proto';
	import { organizationOverview } from './overview-model';

	let { snapshot, offices }: { snapshot: OrgSnapshot; offices: readonly OfficeInfo[] } = $props();

	const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
	const o = $derived(organizationOverview(snapshot, offices));
	const identity = $derived([
		...(o.owner ? [{ term: 'Owner', value: o.owner }] : []),
		...(o.headquarters
			? [{ term: 'Headquarters', value: `${o.headquarters.name} · ${o.headquarters.host}` }]
			: [])
	]);
</script>

<div class="org-overview flex flex-col gap-8 pb-8">
	{#if identity.length}<DescriptionList items={identity} />{/if}

	<section aria-label="Organization at a glance">
		<dl
			class="grid grid-cols-1 gap-px border-y border-line-subtle bg-surface-raised min-[640px]:grid-cols-2 min-[1280px]:grid-cols-4"
		>
			<StatTile
				label="Teams"
				value={String(o.teams.length)}
				detail="View org chart"
				href="/teams/org-chart"
			/>
			<StatTile
				label="Members"
				value={String(o.members.total)}
				detail="{plural(o.members.people, 'person', 'people')} · {plural(
					o.members.agents,
					'agent',
					'agents'
				)}"
				href="/teams/members"
			/>
			<StatTile
				label="Active projects"
				value={String(o.activeProjects)}
				detail="View projects"
				href="/projects"
			/>
			<StatTile
				label="Offices"
				value={String(o.offices.total)}
				detail="{o.offices.online} online · {o.offices.offline} offline"
				href="/settings/offices"
			/>
		</dl>
	</section>

	<section aria-labelledby="org-overview-teams">
		<SectionHead
			id="org-overview-teams"
			title="Teams"
			class="px-4 min-[640px]:px-6 min-[1024px]:px-8"
		>
			{#snippet right()}
				<a
					href={resolve('/teams')}
					class="rounded-sm text-sm/6 font-medium text-fg-muted hover:text-fg focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus"
					>All teams</a
				>
			{/snippet}
		</SectionHead>
		{#if o.teams.length}
			<ul class="mt-2 border-y border-line-subtle" role="list">
				{#each o.teams as team (team.id)}
					<DividedRow class="hover:bg-surface-raised">
						<div class="min-w-0">
							<p class="text-sm/6 font-semibold text-fg">
								<a
									href={resolve(`/teams/${encodeURIComponent(team.id)}` as '/teams')}
									class="focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus"
									><span class="absolute inset-0" aria-hidden="true"></span>{team.name}</a
								>
							</p>
							<p class="text-xs/5 text-fg-muted">
								{team.lead ? `Lead ${team.lead} · ` : ''}{plural(team.members, 'member', 'members')}
							</p>
						</div>
					</DividedRow>
				{/each}
			</ul>
		{:else}
			<EmptyState
				level={3}
				title="No teams yet"
				description="Teams group the people and agents who work together."
			/>
		{/if}
	</section>
</div>
