<!--
  @component
  Right-hand side panel switcher (ThreadPanel, MembersPanel, PinsPanel) for ChatWorkspace.
-->
<script lang="ts">
	import type { OrgSnapshot } from '$lib/proto';
	import {
		type ChatContext,
		type ChatMessage,
		type ChatState,
		type Conversation,
		type MessageRows
	} from '$lib/modules/messaging';
	import { channelOps } from '$lib/modules/messaging/channel-edit';
	import { chatApi } from '../../api';
	import { MembersPanel, MessageRow, ThreadPanel } from '$lib/modules/messaging/ui';
	import { followsWords, pendingToMessage } from '../../helpers';
	import type { PendingMessage } from '../../types';
	import PinsPanel from '../pin-message/PinsPanel.svelte';
	import { collectConversationFiles } from './chat-header-model';
	import type { ChatOverlayController } from './chat-overlays.svelte';
	import type { ChatMessageActions } from './chat-workspace-actions';
	import FilesPanel from './FilesPanel.svelte';

	const chatOps = channelOps(chatApi);

	let {
		root,
		threadConversation,
		ui,
		conversation,
		rows,
		ctx,
		chatState,
		snapshot,
		pins,
		now,
		officeRunning,
		cannotRun,
		bridgePreview,
		pending,
		actions,
		onShowPinned,
		onShowFileMessage,
		onRemovePending,
		onMessageMember
	}: {
		root: ChatMessage | undefined;
		threadConversation: Conversation | undefined;
		ui: ChatOverlayController;
		conversation: Conversation | undefined;
		rows: MessageRows;
		ctx: ChatContext;
		chatState: ChatState;
		snapshot: OrgSnapshot;
		pins: ChatMessage[];
		now: string;
		officeRunning: boolean;
		cannotRun: readonly string[];
		bridgePreview: boolean;
		pending: PendingMessage[];
		actions: ChatMessageActions;
		onShowPinned: (m: ChatMessage) => void;
		onShowFileMessage: (messageId: string) => void;
		onRemovePending: (key: number) => void;
		onMessageMember?: (memberId: string) => void;
	} = $props();

	const files = $derived(
		ui.showFiles && conversation
			? collectConversationFiles(chatState.messages, conversation.id)
			: []
	);
	let activePanel = $state<{ focusClose: () => void } | undefined>();

	export function focusClose() {
		activePanel?.focusClose();
	}
</script>

{#if root && threadConversation}
	<ThreadPanel
		active={ui.rowIsActive}
		onmenu={ui.menuChanged}
		{rows}
		sidebarInline={ui.sidebarInline}
		bind:this={activePanel}
		{root}
		conversation={threadConversation}
		{ctx}
		{chatState}
		{now}
		{officeRunning}
		{cannotRun}
		readOnly={bridgePreview}
		onclose={ui.closeThread}
		onsend={(t, o) => actions.submit(t, o, threadConversation, root.id)}
		onreact={actions.react}
		onturn={actions.turn}
		onmute={actions.mute}
		onpin={chatOps.pin ? actions.pin : undefined}
		onanswer={actions.answer}
		onaccept={actions.accept}
		onhandback={chatOps.handBack ? actions.handBack : undefined}
		onwithdraw={actions.withdraw}
		onselectchannel={actions.selectConversation}
	>
		{#snippet undelivered()}
			{#each pending.filter((p) => p.thread_root_id === root.id) as p (p.key)}
				{@const message = pendingToMessage(p, ctx.actor, now)}
				<MessageRow
					{message}
					{ctx}
					channels={chatState.conversations}
					rowData={rows.forMessage(message)}
					{now}
					inThread={true}
					{officeRunning}
					delivery={{ status: p.status, error: p.error }}
					onselectchannel={actions.selectConversation}
					oncheck={() => void actions.checkStatus(p)}
					onretry={(button) => void actions.deliver(p, true, button)}
					ondismiss={() => onRemovePending(p.key)}
				/>
			{/each}
		{/snippet}
	</ThreadPanel>
{:else if ui.showMembers && conversation}
	<MembersPanel
		sidebarInline={ui.sidebarInline}
		bind:this={activePanel}
		{conversation}
		{ctx}
		{chatState}
		{officeRunning}
		ops={chatOps}
		projectName={(c) => followsWords(c, snapshot)}
		onclose={ui.closeMembers}
		onmute={(id, mode) => actions.muteIn(conversation.id, id, mode)}
		onrename={() => ui.openChannelDialog('rename')}
		onaddpeople={() => ui.openChannelDialog('members')}
		onremove={(id) => actions.removeMember(conversation.id, id)}
		onarchive={() => actions.archiveChannel(conversation)}
		onmessage={onMessageMember}
	/>
{:else if ui.showFiles && conversation}
	<FilesPanel
		sidebarInline={ui.sidebarInline}
		bind:this={activePanel}
		{conversation}
		{ctx}
		{files}
		{now}
		onclose={ui.closeFiles}
		onshow={onShowFileMessage}
	/>
{:else if ui.showPins && conversation}
	<PinsPanel
		sidebarInline={ui.sidebarInline}
		bind:this={activePanel}
		{conversation}
		{ctx}
		{pins}
		{now}
		{officeRunning}
		onclose={ui.closePins}
		onshow={onShowPinned}
		onunpin={chatOps.pin ? actions.pin : undefined}
	/>
{/if}
