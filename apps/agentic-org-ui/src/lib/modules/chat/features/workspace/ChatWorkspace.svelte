<script lang="ts">
	import { onMount, tick, untrack } from 'svelte';
	import { page } from '$app/state';
	import { beforeNavigate, goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { toast } from 'svelte-sonner';
	import { Button } from '$lib/components/ui/button';
	import { shellApi } from '$lib/modules/shell/api';
	import { memberPresence as presence } from '$lib/platform/auth/presence-api';
	import {
		browseChannels,
		composerState,
		conversationView,
		inMainTimeline,
		messageRows,
		pinsIn,
		parseSearch,
		searchMessages,
		sidebar,
		typingWords,
		unreadIn,
		type ChatMessage,
		type ChatSnapshot,
		type ChatView
	} from '$lib/modules/messaging';
	import { ChatSidebar } from '$lib/modules/messaging/ui';
	import type { OrgSnapshot } from '$lib/proto';
	import { chatApi, sender } from '../../api';
	import { conversationSubtitle, copyFreshness, linkedThreadIn } from '../../helpers';
	import type { PendingMessage } from '../../types';
	import { ChatLocationController } from './chat-location.svelte';
	import ChatMessageLinkNotice from './ChatMessageLinkNotice.svelte';
	import { createChatSnapshotLoader } from './chat-loader';
	import { ChatOverlayController } from './chat-overlays.svelte';
	import { createChatMessageActions } from './chat-workspace-actions';
	import {
		findChatThreadRoot,
		linkedThreadErrorFor,
		needsLinkedThread
	} from './chat-linked-thread';
	import {
		AcceptedMessageBuffer,
		liveChatState,
		removeChatConversation,
		settlePending,
		viewerChatContext
	} from './chat-snapshot';
	import {
		chatCommandEnv,
		chatViewChanged,
		chatViewTitle,
		findNewMarkerMessageId,
		findThreadAnchorHighlight,
		resolveChatHistoryTarget,
		resolveChatPanelKind,
		scrollMessageIntoView
	} from './chat-workspace-helpers';
	import ChatConversationColumn from './ChatConversationColumn.svelte';
	import ChatSidePanels from './ChatSidePanels.svelte';
	import ChatWorkspaceDialogs from './ChatWorkspaceDialogs.svelte';
	let { organizationId, snapshot }: { organizationId: string; snapshot: OrgSnapshot } = $props();

	const componentId = $props.id();
	const conversationsId = `${componentId}-conversations`;
	const send = $derived(sender(organizationId));
	let chat = $state.raw<ChatSnapshot | undefined>(
		untrack(() => chatApi.cachedSnapshot?.(organizationId))
	);
	let loadError = $state<string | undefined>();
	let now = $state(new Date().toISOString());
	let inboxCount = $state<number | undefined>();
	let checkingLinkedThread = $state(false);
	const ctx = $derived(viewerChatContext(organizationId, snapshot, now, chat?.directory));
	const cannotRun = $derived(chat?.cannot_run ?? []);
	const chatState = $derived(liveChatState(chat, organizationId, snapshot, presence));
	const rows = $derived(chat ? messageRows(chat.state, ctx) : undefined);
	const bar = $derived(chatState ? sidebar(chatState, ctx) : undefined);
	const officeRunning = $derived(chat?.office_running ?? true);
	const copyAge = $derived(copyFreshness(chat?.copy_at, now));
	let view = $state<ChatView>({ type: 'mentions' });
	let compactPanels = $state(false);
	let conversationEl = $state<HTMLElement | undefined>();
	let panel = $state<{ focusClose: () => void } | undefined>();
	let dialogs = $state<ChatWorkspaceDialogs | undefined>();
	let query = $state('');
	let readMarker = $state<string | undefined>();
	let showMuted = $state(false);
	let openDigest = $state<string | undefined>();
	let started = false;
	let listEl = $state<HTMLElement | undefined>();
	let chatEl = $state<HTMLElement | undefined>();
	let heading = $state<HTMLHeadingElement | undefined>();
	let sidebarToggle = $state<HTMLButtonElement | HTMLAnchorElement | null>(null);
	let conversationNavigation = $state<ReturnType<typeof ChatSidebar>>();
	let pending = $state<PendingMessage[]>([]);
	const ui: ChatOverlayController = new ChatOverlayController({
		getCompactPanels: () => compactPanels,
		getPanelKind: () => panelKind,
		getOfficeRunning: () => officeRunning,
		getConversationEl: () => conversationEl,
		getListEl: () => listEl,
		getHeading: () => heading,
		getSidebarToggle: () => sidebarToggle,
		getPanel: () => panel,
		getDialogs: () => dialogs,
		getNavigation: () => conversationNavigation,
		onWritePlace: () => location.write(),
		onSelectConversation: (id, navigate = true) => select({ type: 'conversation', id }, navigate),
		onResetSearchForThread: (conversationId) => {
			if (chatState && (searching || view.type !== 'conversation' || view.id !== conversationId))
				select({ type: 'conversation', id: conversationId }, false);
		}
	});

	$effect.pre(() => {
		if (!ui.sidebarInline) return;
		untrack(() => {
			const origin = sidebarToggle;
			if (!origin || document.activeElement !== origin) return;
			void tick().then(() => {
				if (
					ui.sidebarInline &&
					(document.activeElement === origin || document.activeElement === document.body)
				)
					conversationNavigation?.focusSelected();
			});
		});
	});

	const bridgePreview = $derived(page.url.searchParams.get('surface') === 'bridge');
	const viewId = $derived(view.type === 'conversation' ? view.id : undefined);
	const conversation = $derived(
		viewId && chatState ? chatState.conversations.find((c) => c.id === viewId) : undefined
	);
	const searching = $derived(query.trim() !== '' && page.url.searchParams.has('q'));
	const convView = $derived(
		conversation && chatState ? conversationView(chatState, ctx, conversation.id) : undefined
	);
	const pins = $derived(conversation && chatState ? pinsIn(chatState, conversation.id) : []);
	const root = $derived(findChatThreadRoot(chatState, viewId, ui.threadRoot));
	const location = new ChatLocationController({
		api: chatApi,
		organizationId: () => organizationId,
		chatState: () => chatState,
		place: () => ({ view, title: viewTitle, threadRoot: ui.threadRoot, query, hasRoot: !!root }),
		apply: (target) => {
			select(target.view, false);
			query = target.query;
			ui.threadRoot = target.threadRoot;
			ui.highlight = target.highlight;
			scrollMessageIntoView(target.highlight, () => listEl);
		},
		queryChanged: (value) => (query = value),
		loadLinked: () => void load(),
		navigate: (next, options) => {
			const destination = `${resolve('/chat')}${next.search}`;
			// eslint-disable-next-line svelte/no-navigation-without-resolve -- destination is built from resolve('/chat') + search params
			return goto(destination, options);
		}
	});
	const linkedTargetPending = $derived(
		chatState ? needsLinkedThread(chatState, root, linkedThreadIn(location.search)) : false
	);
	// Only a message-only lookup requires that exact reply before opening its canonical thread.
	const shownRoot = $derived(
		location.requiresBoundMessage && linkedTargetPending ? undefined : root
	);
	const channelRowLive = (message: ChatMessage): 'off' | undefined =>
		root && message.thread_root_id === root.id ? 'off' : undefined;
	const panelKind = $derived(
		resolveChatPanelKind(conversation, shownRoot, ui.showMembers, ui.showPins)
	);
	$effect(() => {
		const target = panel;
		if (!compactPanels || !panelKind || !target) return;
		untrack(() => {
			const origin = document.activeElement;
			if (origin !== document.body && !conversationEl?.contains(origin)) return;
			void tick().then(() => {
				if (
					panel === target &&
					compactPanels &&
					panelKind &&
					(document.activeElement === document.body || document.activeElement === origin)
				)
					target.focusClose();
			});
		});
	});
	const compose = $derived(
		conversation && chatState
			? composerState(chatState, ctx, conversation, officeRunning, cannotRun)
			: undefined
	);
	const typing = $derived(
		conversation && chatState ? typingWords(chatState.typing, ctx, conversation.id, now) : undefined
	);
	const results = $derived(
		chatState && searching ? searchMessages(chatState, ctx, parseSearch(query)) : []
	);
	const subtitle = $derived(conversation ? conversationSubtitle(conversation, snapshot) : '');
	const viewTitle = $derived(chatViewTitle(searching, view, conversation, ctx));
	const pendingHere = $derived(pending.filter((p) => inMainTimeline(p, conversation)));
	const env = $derived(chatCommandEnv(snapshot, ctx, conversation, chatState));
	const browseRows = $derived(
		chatState ? browseChannels(chatState, ctx, snapshot.projects ?? [], snapshot.teams) : []
	);
	let mounted = false;
	const acceptedBuffer = new AcceptedMessageBuffer();
	const syncInboxCount = () =>
		void shellApi.navigation(organizationId).then(
			(n) => (mounted ? (inboxCount = n.inboxOpen ?? undefined) : undefined),
			() => (mounted ? (inboxCount = undefined) : undefined)
		);
	const handleQueryChange = (value: string) => {
		const enteringSearch = value.trim() !== '' && !searching;
		location.changeQuery(value);
		if (enteringSearch && started) void load();
	};
	const loader = createChatSnapshotLoader({
		chatApi,
		getOrganizationId: () => organizationId,
		getLinkedThread: () => linkedThreadIn(location.search),
		getHistoryTarget: () => resolveChatHistoryTarget(location.search, view, searching, started),
		onCheckingLinkedThread: (checking) => (checkingLinkedThread = checking),
		getSnapshot: () => chat,
		onConversationDenied: (id) => {
			if (chat) chat = removeChatConversation(chat, id);
			pending = pending.filter((message) => message.conversation_id !== id);
			acceptedBuffer.dropConversation(id);
		},
		onSnapshot: (snap, nowIso) => {
			now = nowIso;
			chat = acceptedBuffer.merge(snap);
			pending = settlePending(pending, chat.state.messages);
			loadError = undefined;
			if (mounted && !started && snap.state) {
				location.openFromUrl();
				started = true;
				void syncInboxCount();
			} else if (mounted && ui.threadRoot) {
				const anchor = findThreadAnchorHighlight(location.search, ui.highlight, snap, viewId);
				if (anchor) ui.highlight = anchor;
			}
		},
		onError: (msg) => (loadError = msg)
	});
	const load = () => loader.load().then(() => undefined);
	const retryLoad = () => {
		loadError = undefined;
		void load();
	};
	onMount(() => {
		mounted = true;
		const media = window.matchMedia('(width < 1280px)');
		const syncCompactPanels = () => (compactPanels = media.matches);
		syncCompactPanels();
		media.addEventListener('change', syncCompactPanels);
		location.openFromUrl();
		if (chat?.state && !started) {
			started = true;
			void syncInboxCount();
		}
		// No timer: the loader's live stream reloads on change/resync and resumes from cursors after a gap.
		void load();
		return () => {
			mounted = false;
			ui.dispose();
			location.cancel();
			loader.dispose();
			media.removeEventListener('change', syncCompactPanels);
		};
	});
	$effect(() => {
		const search = page.url.search;
		const pending = location.pending;
		untrack(() => {
			if (location.routeChanged(search, pending) && (!pending || linkedTargetPending)) void load();
		});
	});
	function select(next: ChatView, navigate = true) {
		const changed = chatViewChanged(view, next);
		if (navigate) location.cancel();
		ui.resetForViewChange();
		query = '';
		view = next;
		showMuted = false;
		openDigest = undefined;
		readMarker = next.type === 'conversation' ? chatState?.read_at[next.id] : undefined;
		if (navigate) {
			location.write();
			if (changed && started) void load();
		}
	}
	function showPinnedMessage(m: ChatMessage) {
		if (compactPanels) ui.showPins = false;
		if (view.type !== 'conversation' || view.id !== m.conversation_id) return openMessage(m);
		ui.highlight = m.id;
		scrollMessageIntoView(m.id, () => listEl);
	}
	const openMessage = (m: ChatMessage) => {
		const prev = view;
		location.open({ conversation: m.conversation_id, message: m.id }, false);
		location.write(m.id);
		if (chatViewChanged(prev, view) && started) void load();
	};
	const selectConversation = (id: string) => select({ type: 'conversation', id });
	const removePending = (key: number) => (pending = pending.filter((x) => x.key !== key));
	const actions = createChatMessageActions({
		chatApi,
		getOrganizationId: () => organizationId,
		getSend: () => send,
		getCtx: () => ctx,
		getChatState: () => chatState,
		getEnv: () => env,
		getOfficeRunning: () => officeRunning,
		getListEl: () => listEl,
		focusPlace: () => `${view.type}:${viewId ?? ''}:${ui.threadRoot ?? ''}`,
		load: () => loader.load(),
		isActive: (orgId) => mounted && orgId === organizationId,
		reconcileAccepted: (orgId, item, accepted) => {
			if (!mounted || orgId !== organizationId || !chat || !pending.some((x) => x.key === item.key))
				return false;
			const next = acceptedBuffer.record(chat, item, accepted, ctx.actor, now);
			if (!next) return false;
			chat = next;
			pending = settlePending(pending, next.state.messages);
			return true;
		},
		pushPending: (item) => (pending.push(item), pending[pending.length - 1]),
		removePending,
		openCommandForm: (form) =>
			'error' in form
				? (toast.error(form.error), false)
				: ((ui.command = form), (ui.commandOpen = true), true),
		onTurnHeld: (messageId, opener) => (
			ui.rowActivity.hold(messageId, opener, 'dialog'),
			(ui.commandOpener = opener)
		),
		onSelectConversation: selectConversation
	});
	$effect(() => {
		const c = conversation;
		const s = chatState;
		if (!c || !s) return;
		untrack(() => {
			if (unreadIn(s, ctx, c).unread > 0)
				void actions.act({ method: 'chat.mark_read', conversation_id: c.id }, undefined, true);
		});
	});
	beforeNavigate((navigation) => {
		if (navigation.type !== 'popstate' || !ui.hasOpenOverlay()) return;
		navigation.cancel();
		ui.dismissAllOverlays();
	});
</script>

<svelte:window onkeydown={ui.handleWindowKeydown} />
<svelte:head><title>{location.title} · Chat · Agentic Org</title></svelte:head>

<!-- At high zoom, keep a readable message area and let the shell scroll vertically. -->
<div
	bind:this={chatEl}
	onfocusin={ui.revealChatFocus}
	class="chat-frame relative flex min-h-0 min-w-0"
>
	{#if !chatState && location.status}
		<ChatMessageLinkNotice status={location.status} onRetry={location.retry} />
	{:else if loadError}
		<div class="m-8 space-y-3">
			<p class="text-sm/6 text-danger" role="alert">{loadError}</p>
			<Button type="button" size="sm" variant="outline" data-testid="chat-retry" onclick={retryLoad}
				>Retry</Button
			>
		</div>
	{:else if !chatState || !bar || !rows}
		<p class="m-8 text-sm/6 text-fg-muted" role="status">Loading chat…</p>
	{:else}
		<ChatSidebar
			bind:this={conversationNavigation}
			{bar}
			{inboxCount}
			{view}
			{ctx}
			{officeRunning}
			container={chatEl}
			id={conversationsId}
			bind:inline={ui.sidebarInline}
			bind:open={ui.sidebarOpen}
			onCloseFocus={ui.closeSidebarFocus}
			onselect={select}
			onnewchannel={(opener) => ui.startSidebarDialog('channel', opener)}
			onnewmessage={(opener) => ui.startSidebarDialog('dm', opener)}
			onbrowse={ui.openBrowse}
			onopendm={actions.openDm}
		/>

		<ChatConversationColumn
			bind:conversationEl
			bind:listEl
			bind:heading
			bind:sidebarToggle
			bind:showMuted
			bind:openDigest
			inert={(compactPanels && !!panelKind) || ui.sidebarOpen}
			{viewTitle}
			{subtitle}
			{conversation}
			{searching}
			sample={!!chat?.sample}
			sidebarInline={ui.sidebarInline}
			sidebarOpen={ui.sidebarOpen}
			{conversationsId}
			{inboxCount}
			pinCount={pins.length}
			showPins={ui.showPins}
			showMembers={ui.showMembers}
			{query}
			{bridgePreview}
			{officeRunning}
			{copyAge}
			{results}
			{view}
			{bar}
			{convView}
			{chatState}
			{ctx}
			{rows}
			{now}
			newAt={findNewMarkerMessageId(readMarker, convView?.shown, ctx.actor)}
			highlight={ui.highlight}
			{typing}
			{compose}
			leaveMissingThread={ui.threadRoot && !shownRoot ? ui.closeThread : undefined}
			messageLinkStatus={location.status}
			onRetryMessageLink={location.retry}
			checkingLinkedThread={checkingLinkedThread || !!location.pending}
			linkedThreadError={linkedThreadErrorFor(chat?.linkedThreadError, location.search)}
			historyError={viewId ? chat?.historyErrors?.[viewId] : undefined}
			onRetryHistory={load}
			{cannotRun}
			{pendingHere}
			{actions}
			rowIsActive={ui.rowIsActive}
			onmenu={ui.menuChanged}
			{channelRowLive}
			onOpenSidebar={ui.openSidebar}
			onTogglePins={ui.togglePins}
			onToggleMembers={ui.toggleMembers}
			onQueryChange={handleQueryChange}
			onOpenThread={ui.openThread}
			{dialogs}
			onOpenMessage={openMessage}
			onRemovePending={removePending}
		/>

		<ChatSidePanels
			bind:this={panel}
			root={shownRoot}
			threadConversation={shownRoot ? conversation : undefined}
			showMembers={ui.showMembers}
			showPins={ui.showPins}
			{conversation}
			{rows}
			sidebarInline={ui.sidebarInline}
			{ctx}
			{chatState}
			{snapshot}
			{pins}
			{now}
			{officeRunning}
			{cannotRun}
			{bridgePreview}
			{pending}
			rowIsActive={ui.rowIsActive}
			{actions}
			onmenu={ui.menuChanged}
			onCloseThread={ui.closeThread}
			onCloseMembers={ui.closeMembers}
			onClosePins={ui.closePins}
			onRenameChannel={() => ui.openChannelDialog('rename')}
			onAddPeople={() => ui.openChannelDialog('members')}
			onShowPinned={showPinnedMessage}
			onRemovePending={removePending}
			onMessageMember={actions.openDm}
		/>
	{/if}
</div>

<ChatWorkspaceDialogs
	bind:this={dialogs}
	{organizationId}
	{snapshot}
	{ctx}
	{conversation}
	{officeRunning}
	{browseRows}
	{send}
	{load}
	channelMode={ui.channelMode}
	bind:channelOpen={ui.channelOpen}
	bind:dmOpen={ui.dmOpen}
	bind:browseOpen={ui.browseOpen}
	bind:commandOpen={ui.commandOpen}
	command={ui.command}
	sidebarDialogMode={ui.sidebarDialogMode}
	hasCommandOpener={!!ui.commandOpener}
	onFinishSidebarDialog={ui.finishSidebarDialog}
	onBrowseReturn={ui.browseReturn}
	onBrowseShow={ui.browseShow}
	onReturnCommandFocus={ui.returnCommandFocus}
	onSelectConversation={selectConversation}
/>

<style>
	.chat-frame {
		--chat-header-height: 4rem;
		height: calc(100dvh - var(--chat-header-height));
	}
	@media (width < 640px) {
		.chat-frame {
			--chat-header-height: 3.5rem;
		}
	}
	@media (width < 640px), (height <= 320px) {
		.chat-frame {
			min-height: 28rem;
		}
		/* Include the sticky shell header when scrolling brings focus into view. */
		.chat-frame :global(:focus) {
			scroll-margin-block-start: var(--chat-header-height);
		}
	}
</style>
