<!--
  @component
  The Repositories section of a project's Settings: each association has its own required integration branch, saved
  on its own. Not rendered when the projects API cannot save repositories (the parent leaves it out).
-->
<script lang="ts">
	import { tick, untrack } from 'svelte';
	import { errorClass, mobileButton, inputClass, selectClass } from '$lib/components/classes';
	import { neighbourFocus } from '$lib/components/focus';
	import { Button } from '$lib/components/ui/button';
	import { Input } from '$lib/components/ui/input';
	import { Label } from '$lib/components/ui/label';
	import { projectsApi } from '../../api';
	import { branchProblem } from '../../present';
	import type { ProjectDetail, RepositoryChoice } from '../../types';
	import { SectionSave } from './save.svelte';
	import SettingsSection from './SettingsSection.svelte';

	let {
		p,
		org,
		locked,
		registered,
		reload
	}: {
		p: ProjectDetail;
		org: string;
		locked: boolean;
		registered: RepositoryChoice[] | undefined;
		reload: () => Promise<void>;
	} = $props();

	const repoSave = new SectionSave(() => reload());
	type Association = { repositoryId: string; integrationBranch: string };
	const fromProject = () =>
		p.repositories.map((r) => ({
			repositoryId: r.repositoryId,
			integrationBranch: r.integrationBranch
		}));
	let associations = $state<Association[]>(untrack(fromProject));
	let adding = $state('');
	let repoTouched = $state(false);
	const repoDirty = $derived(
		JSON.stringify(associations.map((a) => [a.repositoryId, a.integrationBranch.trim()])) !==
			JSON.stringify(fromProject().map((a) => [a.repositoryId, a.integrationBranch]))
	);
	const registration = (id: string) => registered?.find((r) => r.id === id);
	const unassociated = $derived(
		(registered ?? []).filter((r) => !associations.some((a) => a.repositoryId === r.id))
	);

	function addRepository() {
		const r = registration(adding);
		if (!r) return;
		associations.push({ repositoryId: r.id, integrationBranch: r.defaultBranch });
		adding = '';
		repoSave.edited();
		void tick().then(() => document.getElementById(`settings-branch-${r.id}`)?.focus());
	}

	function removeRepository(event: MouseEvent, id: string) {
		const focusNext = neighbourFocus(event.currentTarget as HTMLElement, () =>
			document.getElementById('settings-add-repository')
		);
		associations = associations.filter((a) => a.repositoryId !== id);
		repoSave.edited();
		void focusNext();
	}

	async function saveRepositories(form: HTMLFormElement) {
		repoTouched = true;
		if (associations.some((a) => branchProblem(a.integrationBranch))) {
			await tick();
			form.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus();
			return;
		}
		const ok = await repoSave.run(
			() =>
				projectsApi.setRepositories(org, p.id, {
					repositories: associations.map((a) => ({
						repositoryId: a.repositoryId,
						integrationBranch: a.integrationBranch.trim()
					})),
					expectedRevision: p.revision
				}),
			p.name
		);
		if (ok) {
			associations = fromProject();
			repoTouched = false;
		} else if (repoSave.refusal?.field) {
			// A refusal focuses the field it is about (§6a).
			await tick();
			form.querySelector<HTMLElement>('#settings-add-repository')?.focus();
		}
	}
</script>

<SettingsSection
	id="settings-repositories"
	title="Repositories"
	description="The code repositories the project's tasks work in. Each has its own integration branch for this project; a project needs none to keep docs."
	save={repoSave}
	{locked}
	dirty={repoDirty}
	onsubmit={saveRepositories}
>
	{#if associations.length === 0}
		<p class="text-sm/6 text-fg-muted" data-testid="no-repositories">No repositories yet.</p>
	{:else}
		<ul role="list" class="divide-y divide-line-subtle border-y border-line-subtle">
			{#each associations as a (a.repositoryId)}
				{@const r =
					registration(a.repositoryId) ??
					p.repositories.find((x) => x.repositoryId === a.repositoryId)}
				{@const error = repoTouched ? branchProblem(a.integrationBranch) : undefined}
				<li class="py-4" data-repository={a.repositoryId}>
					<div class="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
						<div class="min-w-0">
							<p class="font-mono text-sm/6 text-fg [overflow-wrap:anywhere]">
								{r?.key ?? a.repositoryId}
							</p>
							<p class="text-xs/5 text-fg-muted [overflow-wrap:anywhere]">
								{r?.kind === 'local' ? 'Local only: no remote' : (r?.remoteUrl ?? '')}
							</p>
						</div>
						<Button
							type="button"
							variant="ghost"
							class="text-fg-secondary {mobileButton}"
							aria-label="Remove {r?.key ?? 'repository'}"
							onclick={(e: MouseEvent) => removeRepository(e, a.repositoryId)}>Remove</Button
						>
					</div>
					<Label for="settings-branch-{a.repositoryId}" class="mt-3">Integration branch</Label>
					<Input
						id="settings-branch-{a.repositoryId}"
						bind:value={a.integrationBranch}
						autocomplete="off"
						autocapitalize="none"
						spellcheck={false}
						class="mt-2 font-mono {inputClass}"
						aria-invalid={error ? true : undefined}
						aria-describedby={error ? `settings-branch-${a.repositoryId}-error` : undefined}
						oninput={() => repoSave.edited()}
					/>
					{#if error}<p id="settings-branch-{a.repositoryId}-error" class={errorClass}>
							{error}
						</p>{/if}
				</li>
			{/each}
		</ul>
	{/if}
	{#if repoSave.refusal?.field === 'repositories'}
		<p class={errorClass} role="alert">{repoSave.refusal.message}</p>
	{/if}
	<div class="flex flex-wrap items-end gap-3">
		<div class="min-w-0 flex-1 basis-56">
			<Label for="settings-add-repository">Add a repository</Label>
			<select
				id="settings-add-repository"
				bind:value={adding}
				class="mt-2 {selectClass}"
				aria-describedby="settings-add-help"
			>
				<option value="">{registered ? 'Choose a registered repository' : 'Loading…'}</option>
				{#each unassociated as r (r.id)}<option value={r.id}>{r.key}</option>{/each}
			</select>
		</div>
		<Button
			type="button"
			variant="outline"
			class={mobileButton}
			disabled={!adding}
			aria-describedby="settings-add-help"
			onclick={addRepository}>Add</Button
		>
		<p id="settings-add-help" class="w-full text-xs/5 text-fg-muted">
			{unassociated.length || !registered
				? 'Choose one, then Add. It is saved with Save repositories.'
				: 'Every registered repository is already here.'}
		</p>
	</div>
</SettingsSection>
