<!--
  @component
  Top-bar New (app-shell-ux §0.2): an outline menu button that opens the creation flows that exist, in the
  spec's order: Project, Work item, Request, Message, a separator, Hire an agent (the Hire page), Add a person.
  Project opens New project on the Projects page. Work item and Request open the Work items capture dialog.
  Below 640 px it is a 44 px icon button named New. `openMenu()` is what the N / Shift+N shortcut calls.
  Closing or finishing a flow returns focus to this button.
-->
<script module lang="ts">
	export type NewMenuAction = 'task' | 'request' | 'project' | 'hire' | 'message' | 'person';
</script>

<script lang="ts">
	import type { Component } from 'svelte';
	import { goto, invalidate } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { toast } from 'svelte-sonner';
	import { Tooltip, mergeProps } from 'bits-ui';
	import MiniIcon from '$lib/components/MiniIcon.svelte';
	import * as DropdownMenu from '$lib/components/ui/dropdown-menu';
	import { hireUrl } from '$lib/modules/employees/hire';
	import { newProjectUrl } from '$lib/modules/projects/present';
	import { taskHref } from '$lib/modules/workitems/present';
	import { areaCapability } from '$lib/platform/workspace/capabilities';
	import { focusDestinationHeading } from '$lib/platform/workspace/focus-destination';
	import { maybeShellData } from './shell-data.svelte';
	import type { chatMembers as ChatMembersFn } from '$lib/modules/messaging/model';
	import { toAppError } from '$lib/proto';
	import { orgApi } from '$lib/modules/organization/api';
	import { withoutFormer } from '$lib/modules/organization/model';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import { viewerAccess } from '$lib/platform/auth/viewer-role';
	import { viewerMemberId } from '$lib/platform/auth/viewer-member';
	import { sessionFor } from '$lib/modules/organization/session';
	import type { Connection, OrgSnapshot } from '$lib/proto';

	let {
		connection,
		shortcutHint = false,
		headless = false
	}: { connection: Connection; shortcutHint?: boolean; headless?: boolean } = $props();

	const organizationId = $derived(connection.organization.id);
	const workAvailable = $derived(areaCapability('/work').available);
	const shellData = maybeShellData();
	const access = $derived(viewerAccess(appSession.state, organizationId, shellData?.snapshot));
	let menuOpen = $state(false);
	let trigger = $state<HTMLButtonElement | null>(null);
	let snapshot = $state.raw<OrgSnapshot | undefined>();
	let capture = $state<{ organizationId: string; mode: 'work_item' | 'request'; open: boolean }>();
	let messageOpen = $state(false);
	let personOpen = $state(false);
	let loading = $state(false);

	// Loaded on demand on first open and kept mounted so dirty-close guards & bits-ui focus return stay intact.
	// eslint-disable-next-line @typescript-eslint/no-explicit-any -- lazily imported Svelte component props vary per dialog
	let CaptureDialogComp = $state.raw<Component<any> | undefined>();
	// eslint-disable-next-line @typescript-eslint/no-explicit-any -- lazily imported Svelte component props vary per dialog
	let NewMessageDialogComp = $state.raw<Component<any> | undefined>();
	let chatMembersFn = $state.raw<typeof ChatMembersFn | undefined>();
	// eslint-disable-next-line @typescript-eslint/no-explicit-any -- lazily imported Svelte component props vary per dialog
	let AddPersonSheetComp = $state.raw<Component<any> | undefined>();

	async function startCaptureFlow(mode: 'work_item' | 'request') {
		if (!workAvailable) {
			void goto(resolve('/work?new=1' as '/work'));
			return;
		}
		const requestedOrgId = organizationId;
		loading = true;
		try {
			if (!CaptureDialogComp) {
				const mod = await import('$lib/modules/workitems/features/capture/CaptureDialog.svelte');
				CaptureDialogComp = mod.default;
			}
			if (requestedOrgId === organizationId)
				capture = { organizationId: requestedOrgId, mode, open: true };
		} catch (e) {
			toast.error("Couldn't open that form", { description: toAppError(e).message });
			trigger?.focus();
		} finally {
			loading = false;
		}
	}

	/** Opens the menu; the N / Shift+N shortcut calls this. */
	export function openMenu() {
		if (headless) {
			if (workAvailable) void startCaptureFlow('work_item');
			else void goto(resolve(newProjectUrl() as '/'));
			return;
		}
		menuOpen = true;
	}

	/** Invokes a real creation flow directly (used by CMD+K Actions). */
	export function runAction(kind: NewMenuAction) {
		switch (kind) {
			case 'task':
				void startCaptureFlow('work_item');
				break;
			case 'request':
				void startCaptureFlow('request');
				break;
			case 'project':
				void goto(resolve(newProjectUrl() as '/'));
				break;
			case 'hire':
				void goto(resolve(hireUrl() as '/')).then(focusDestinationHeading);
				break;
			case 'message':
				void startOrgFlow('message');
				break;
			case 'person':
				void startOrgFlow('person');
				break;
		}
	}

	// Message and Add a person read the current organization snapshot; Work item / Request load their own choices.
	async function startOrgFlow(name: 'message' | 'person') {
		loading = true;
		try {
			const [view, mod, modelMod] = await Promise.all([
				orgApi.view(organizationId),
				name === 'message'
					? NewMessageDialogComp
						? Promise.resolve(undefined)
						: import('$lib/modules/messaging/features/open-dm/NewMessageDialog.svelte')
					: AddPersonSheetComp
						? Promise.resolve(undefined)
						: import('$lib/modules/organization/features/add-person/AddPersonSheet.svelte'),
				name === 'message' && !chatMembersFn
					? import('$lib/modules/messaging/model')
					: Promise.resolve(undefined)
			]);
			snapshot = view.snapshot;
			if (name === 'message') {
				if (mod) NewMessageDialogComp = mod.default;
				if (modelMod) chatMembersFn = modelMod.chatMembers;
				messageOpen = true;
			} else {
				if (mod) AddPersonSheetComp = mod.default;
				personOpen = true;
			}
		} catch (e) {
			toast.error("Couldn't open that form", { description: toAppError(e).message });
			trigger?.focus();
		} finally {
			loading = false;
		}
	}

	const session = $derived(sessionFor(orgApi, organizationId));

	async function openDm(ids: string[]) {
		const { sender: chatSender } = await import('$lib/modules/messaging/api');
		const accepted = await chatSender(organizationId)({ method: 'dm.open', members: ids });
		messageOpen = false;
		await goto(
			resolve(
				accepted.conversation_id
					? `/chat?c=${encodeURIComponent(accepted.conversation_id)}`
					: '/chat'
			)
		);
	}
	async function added(r: { name: string; problems: string[] }) {
		await invalidate('app:org');
		if (r.problems.length === 0) toast.success(`Added ${r.name}.`);
		else
			toast.warning(`Added ${r.name}, but not everything went through.`, {
				description: r.problems.join(' ')
			});
	}
	const itemClass = 'min-h-9 max-[639px]:min-h-11';
</script>

{#if !headless}
	<Tooltip.Provider delayDuration={150}>
		<DropdownMenu.Root bind:open={menuOpen}>
			<Tooltip.Root disabled={menuOpen}>
				<DropdownMenu.Trigger bind:ref={trigger}>
					{#snippet child({ props: menuProps })}
						<Tooltip.Trigger>
							{#snippet child({ props: tipProps })}
								<button
									{...mergeProps(menuProps, tipProps)}
									type="button"
									aria-label="New"
									aria-busy={loading}
									aria-keyshortcuts={shortcutHint ? 'N Shift+N' : undefined}
									class="inline-flex shrink-0 items-center justify-center gap-x-1.5 rounded-md text-sm/6 font-semibold text-fg outline-1 -outline-offset-1 outline-field-border hover:bg-surface-raised focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus max-[639px]:size-11 min-[640px]:h-9 min-[640px]:px-3 [@media(pointer:coarse)]:min-h-11 [@media(pointer:coarse)]:min-w-11 [@media(width<=720px)]:min-h-11 [@media(width<=720px)]:min-w-11"
								>
									<MiniIcon name="plus" class="size-5 text-fg-muted" />
									<span class="max-[639px]:sr-only" aria-hidden="true">New</span>
									{#if shortcutHint}
										<kbd
											aria-hidden="true"
											class="rounded border border-line px-1.5 font-sans text-xs/5 font-normal text-fg-muted max-[1023px]:hidden"
											>N</kbd
										>
									{/if}
								</button>
							{/snippet}
						</Tooltip.Trigger>
					{/snippet}
				</DropdownMenu.Trigger>
				<Tooltip.Portal>
					<Tooltip.Content
						side="bottom"
						sideOffset={6}
						class="z-50 rounded-md bg-surface-overlay px-2.5 py-1 text-xs/5 font-medium text-fg shadow-md ring-1 ring-line min-[640px]:hidden"
						>New</Tooltip.Content
					>
				</Tooltip.Portal>
			</Tooltip.Root>
			<DropdownMenu.Content align="end" class="w-56 bg-surface ring-line">
				<!-- The Projects page opens New project; the sheet takes focus, and returns it to that page's heading. -->
				<DropdownMenu.Item class={itemClass} onSelect={() => goto(resolve(newProjectUrl() as '/'))}
					>Project</DropdownMenu.Item
				>
				{#if workAvailable}
					<DropdownMenu.Item class={itemClass} onSelect={() => void startCaptureFlow('work_item')}
						>Work item</DropdownMenu.Item
					>
					<DropdownMenu.Item class={itemClass} onSelect={() => void startCaptureFlow('request')}
						>Request</DropdownMenu.Item
					>
				{/if}
				<DropdownMenu.Item class={itemClass} onSelect={() => startOrgFlow('message')}
					>Message</DropdownMenu.Item
				>
				{#if access.canHire() || access.canAddPerson}
					<DropdownMenu.Separator class="bg-surface-overlay" />
				{/if}
				<!-- Hire is a page of its own (our-org-in-the-app §7): opening it moves focus to its heading. -->
				{#if access.canHire()}
					<DropdownMenu.Item
						class={itemClass}
						onSelect={() => goto(resolve(hireUrl() as '/')).then(focusDestinationHeading)}
						>Hire an agent</DropdownMenu.Item
					>
				{/if}
				{#if access.canAddPerson}
					<DropdownMenu.Item class={itemClass} onSelect={() => startOrgFlow('person')}
						>Add a person</DropdownMenu.Item
					>
				{/if}
			</DropdownMenu.Content>
		</DropdownMenu.Root>
	</Tooltip.Provider>
{/if}

{#if workAvailable && CaptureDialogComp && capture?.organizationId === organizationId}
	{#key capture.organizationId}
		<CaptureDialogComp
			bind:open={capture.open}
			{organizationId}
			initialType={capture.mode === 'request' ? 'request' : 'task'}
			allowTypeSwitch={capture.mode === 'work_item'}
			oncreated={(created: { ref: string }) => {
				void shellData?.refresh();
				void goto(resolve(taskHref(created.ref) as '/'));
			}}
		/>
	{/key}
{/if}

{#if snapshot && NewMessageDialogComp && chatMembersFn}
	<NewMessageDialogComp
		bind:open={messageOpen}
		members={chatMembersFn(snapshot)}
		viewer={viewerMemberId(appSession.state, organizationId, snapshot)}
		onsubmit={openDm}
	/>
{/if}

{#if snapshot && AddPersonSheetComp}
	<AddPersonSheetComp
		bind:open={personOpen}
		snapshot={withoutFormer(snapshot)}
		{session}
		organization={connection.organization.name}
		ondone={added}
	/>
{/if}
