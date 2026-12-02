<!--
  @component
  The Open thread side panel (our-org-in-the-app §6): an authorized thread, read-only. Reading never grants
  authority to answer: unless the owner is a participant allowed to reply, the panel says "Reading as the
  owner. To weigh in, message {agent}". A message the owner may not see is named as hidden, not skipped.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { tick } from 'svelte';
	import Avatar from '$lib/components/Avatar.svelte';
	import AttachmentGallery from '$lib/components/attachments/AttachmentGallery.svelte';
	import ErrorState from '$lib/components/ErrorState.svelte';
	import SkeletonRows from '$lib/components/SkeletonRows.svelte';
	import { Button } from '$lib/components/ui/button';
	import {
		Sheet,
		SheetContent,
		SheetDescription,
		SheetHeader,
		SheetTitle
	} from '$lib/components/ui/sheet';
	import { accountZone, formatClock, formatDate, formatFull } from '$lib/modules/preferences';
	import { registerModalBack } from '$lib/platform/workspace/modal-back';
	import { toAppError, type AppError } from '$lib/proto';
	import { activityApi } from '../../api';
	import type { ActivityThread, ActivityThreadTarget } from '../../types';

	let {
		open = $bindable(false),
		organizationId,
		target,
		title,
		accessRevoked,
		onRefreshAccess,
		onConversationDenied,
		onCloseAutoFocus
	}: {
		open: boolean;
		organizationId: string;
		target: ActivityThreadTarget;
		/** Who the thread is with, for the panel's title. */
		title: string;
		accessRevoked: boolean;
		onRefreshAccess: () => void;
		onConversationDenied: (organizationId: string, conversationId: string) => void;
		onCloseAutoFocus?: (event: Event) => void;
	} = $props();

	let phase = $state<'loading' | 'ready' | 'error'>('loading');
	let thread = $state.raw<ActivityThread | undefined>();
	let failure = $state<string | undefined>();
	let loadingOlder = $state(false);
	let olderFailure = $state<string | undefined>();
	let active: AbortController | undefined;
	let revalidatePending = false;
	let messageList = $state<HTMLOListElement>();
	const threadId = $derived(target.id);
	const conversationId = $derived(target.conversationId);
	// Revoked access shows the error and never the last thread, without rewriting the loader's state.
	const shownPhase = $derived(accessRevoked ? 'error' : phase);
	const shownThread = $derived(accessRevoked ? undefined : thread);

	function revoked(error: AppError) {
		return error.code === 'not_found' || error.code === 'not_authorized';
	}

	function fail(error: AppError) {
		thread = undefined;
		failure = error.message;
		phase = 'error';
	}

	async function readThread(
		orgId: string,
		selection: ActivityThreadTarget,
		signal: AbortSignal,
		cursor?: number
	) {
		let denied = false;
		const report = () => {
			if (denied) return;
			denied = true;
			onConversationDenied(orgId, selection.conversationId);
		};
		try {
			return await activityApi.thread(orgId, selection, signal, cursor, report);
		} catch (error) {
			if (!signal.aborted) {
				const failure = toAppError(error);
				if (revoked(failure)) {
					fail(failure);
					report();
				}
			}
			throw error;
		}
	}

	function finish(request: AbortController, orgId: string, selection: ActivityThreadTarget) {
		if (active !== request) return;
		active = undefined;
		if (!revalidatePending) return;
		revalidatePending = false;
		void load(orgId, selection, true);
	}

	async function load(orgId: string, selection: ActivityThreadTarget, revalidate = false) {
		if (revalidate && active) {
			revalidatePending = true;
			return;
		}
		if (revalidate && !thread) return;
		active?.abort();
		const request = new AbortController();
		active = request;
		if (!revalidate) {
			phase = 'loading';
			failure = undefined;
			thread = undefined;
			loadingOlder = false;
			olderFailure = undefined;
		}
		try {
			const found = await readThread(orgId, selection, request.signal);
			if (request.signal.aborted) return;
			thread = revalidate && thread ? refreshThread(thread, found) : found;
			phase = 'ready';
		} catch (e) {
			if (request.signal.aborted) return;
			const error = toAppError(e);
			if (!revalidate && !revoked(error)) fail(error);
		} finally {
			finish(request, orgId, selection);
		}
	}

	function refreshThread(current: ActivityThread, latest: ActivityThread): ActivityThread {
		const latestIds = new Set(latest.messages.map(({ id }) => id));
		const carried = current.messages.filter(({ id }) => !latestIds.has(id));
		const overlaps = carried.length < current.messages.length;
		return {
			...latest,
			messages: [...carried, ...latest.messages].sort((a, b) => a.at.localeCompare(b.at)),
			// If the refreshed page has moved past loaded messages, page back from the new gap.
			nextCursor: overlaps ? current.nextCursor : latest.nextCursor
		};
	}

	async function loadOlder(event: MouseEvent) {
		const current = thread;
		if (!current || current.nextCursor === undefined || loadingOlder) return;
		const loadButton = event.currentTarget;
		const orgId = organizationId;
		const selection = { id: threadId, conversationId };
		if (active) {
			revalidatePending = true;
			active.abort();
		}
		const request = new AbortController();
		active = request;
		loadingOlder = true;
		olderFailure = undefined;
		try {
			const older = await readThread(orgId, selection, request.signal, current.nextCursor);
			if (request.signal.aborted) return;
			const moveFocus = older.nextCursor === undefined && document.activeElement === loadButton;
			const loadedIds = new Set(current.messages.map((message) => message.id));
			thread = {
				...older,
				messages: [
					...older.messages.filter((message) => !loadedIds.has(message.id)),
					...current.messages
				].sort((a, b) => a.at.localeCompare(b.at))
			};
			if (moveFocus) {
				await tick();
				if (!request.signal.aborted) messageList?.focus();
			}
		} catch (error) {
			if (request.signal.aborted) return;
			const appError = toAppError(error);
			if (!revoked(appError)) olderFailure = appError.message;
		} finally {
			if (!request.signal.aborted) loadingOlder = false;
			finish(request, orgId, selection);
		}
	}

	$effect(() => {
		if (!open || accessRevoked) return;
		const orgId = organizationId;
		const selection = { id: threadId, conversationId };
		const stop = activityApi.onThreadInvalidated(orgId, () => void load(orgId, selection, true));
		void load(orgId, selection);
		return () => {
			stop();
			active?.abort();
			active = undefined;
			revalidatePending = false;
		};
	});
	const attachModalBack = () => registerModalBack(() => (open = false));
	const now = $derived(new Date());
</script>

<Sheet bind:open>
	<SheetContent side="right" class="w-full gap-0 sm:max-w-md" {onCloseAutoFocus}>
		<SheetHeader class="border-b border-line pr-14">
			<SheetTitle class="text-base/7 font-semibold [overflow-wrap:anywhere]">
				{accessRevoked ? 'Conversation unavailable' : `Thread with ${title}`}
			</SheetTitle>
			<SheetDescription class="text-sm/6" data-testid="thread-owner-line">
				{#if shownPhase === 'ready' && shownThread?.ownerMayReply}
					You are in this conversation.
					<a
						href={resolve(
							`/chat?c=${encodeURIComponent(target.conversationId)}&thread=${encodeURIComponent(shownThread.id)}` as '/chat'
						)}
						class="rounded-sm font-semibold text-link hover:text-brand-text focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus"
						>Reply in Chat</a
					>
				{:else if shownPhase === 'ready'}
					Read-only. To respond, message {shownThread?.counterpart.name ?? title}.
				{/if}
			</SheetDescription>
		</SheetHeader>
		<div class="min-h-0 flex-1 overflow-y-auto" {@attach attachModalBack}>
			{#if shownPhase === 'loading'}
				<SkeletonRows label="the thread" rows={4} avatar />
			{:else if shownPhase === 'error'}
				<ErrorState
					title="Couldn't load the thread"
					message={failure ??
						(accessRevoked
							? 'That conversation is no longer available.'
							: 'The office did not answer. Try again.')}
					onretry={accessRevoked ? onRefreshAccess : () => load(organizationId, target)}
				/>
			{:else if shownThread}
				{#if shownThread.nextCursor !== undefined}
					<div class="flex flex-col items-start gap-2 border-b border-line-subtle px-4 py-3">
						<Button
							type="button"
							variant="outline"
							size="sm"
							aria-disabled={loadingOlder}
							onclick={loadOlder}
						>
							{loadingOlder ? 'Loading older messages…' : 'Load older messages'}
						</Button>
						{#if olderFailure}
							<p role="alert" class="text-sm/6 text-danger-text">{olderFailure}</p>
						{/if}
					</div>
				{/if}
				{#if shownThread.messages.length === 0}
					<p class="px-4 py-8 text-sm/6 text-fg-muted">No messages in this thread yet.</p>
				{:else}
					<ol
						bind:this={messageList}
						tabindex="-1"
						class="divide-y divide-line-subtle"
						aria-label="Messages"
					>
						{#each shownThread.messages as message (message.id)}
							{@const at = new Date(message.at)}
							<li class="flex gap-x-3 px-4 py-4">
								<Avatar name={message.from.name} size="sm" class="mt-0.5" />
								<div class="min-w-0 flex-1">
									<p class="text-sm/6">
										<span class="font-semibold text-fg">{message.from.name}</span>
										<time
											datetime={at.toISOString()}
											class="ml-2 text-xs/5 text-fg-muted"
											title={formatFull(at, accountZone.zone)}
											>{formatDate(at, accountZone.zone, now)}, {formatClock(
												at,
												accountZone.zone
											)}<span class="sr-only"> ({formatFull(at, accountZone.zone)})</span></time
										>
									</p>
									{#if message.body !== undefined}
										<p class="mt-1 text-sm/6 text-fg-body [overflow-wrap:anywhere]">
											{message.body}
										</p>
										{#if message.attachments?.length}<AttachmentGallery
												attachments={message.attachments}
												{organizationId}
												compact
												lazy
											/>{/if}
									{:else}
										<p class="mt-1 text-sm/6 text-fg-muted">This message isn't shared with you.</p>
									{/if}
								</div>
							</li>
						{/each}
					</ol>
				{/if}
			{/if}
		</div>
	</SheetContent>
</Sheet>
