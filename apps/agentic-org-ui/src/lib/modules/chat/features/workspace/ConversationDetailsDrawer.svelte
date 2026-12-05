<!--
  @component
  Responsive <1000px Conversation Details <dl> drawer surfacing channel/DM metadata cleanly
  without overflowing narrow viewports or 200% text scale.
-->
<script lang="ts">
	import Bell from '@lucide/svelte/icons/bell';
	import Eye from '@lucide/svelte/icons/eye';
	import Folder from '@lucide/svelte/icons/folder';
	import { resolve } from '$app/paths';
	import type { ConversationHeaderMeta } from './chat-header-model';

	let {
		id,
		meta,
		showMembers,
		onToggleMembers,
		onJumpToMessage
	}: {
		id: string;
		meta: ConversationHeaderMeta;
		showMembers: boolean;
		onToggleMembers: (opener: HTMLElement) => void;
		onJumpToMessage: (messageId: string) => void;
	} = $props();

	const inboxHrefParts = $derived.by(() => {
		const raw = meta.dmRequests?.elsewhereHref ?? '/inbox';
		const qIndex = raw.indexOf('?');
		return qIndex >= 0
			? { pathname: raw.slice(0, qIndex) as '/inbox', suffix: raw.slice(qIndex) }
			: { pathname: raw as '/inbox', suffix: '' };
	});
</script>

<dl {id} class="chat-details" aria-label="Conversation details" data-testid="conversation-details">
	{#if meta.readingAsOwner}
		<div class="chat-details-row">
			<dt>Access</dt>
			<dd>
				<span class="chat-details-readas">
					<Eye class="size-3.5 shrink-0" aria-hidden="true" />
					<span>Reading as the owner</span>
				</span>
			</dd>
		</div>
	{/if}

	{#if meta.dmPeer}
		{#if meta.dmPeer.role}
			<div class="chat-details-row">
				<dt>Role</dt>
				<dd>{meta.dmPeer.role}</dd>
			</div>
		{/if}
		<div class="chat-details-row">
			<dt>Kind</dt>
			<dd>{meta.dmPeer.kindWord}</dd>
		</div>
		{#if meta.dmPeer.connectionSummary}
			<div class="chat-details-row">
				<dt>Connection</dt>
				<dd>{meta.dmPeer.connectionSummary}</dd>
			</div>
		{/if}
		{#if (meta.dmRequests?.hereCount ?? 0) > 0 || (meta.dmRequests?.elsewhereCount ?? 0) > 0 || meta.dmPeer.presenceWord}
			<div class="chat-details-row">
				<dt>Status</dt>
				<dd>
					{#if meta.dmRequests && (meta.dmRequests.hereCount > 0 || meta.dmRequests.elsewhereCount > 0)}
						<span class="chat-details-status" data-testid="details-dm-requests">
							{#if meta.dmRequests.hereLabel && meta.dmRequests.firstHereId}
								{@const firstAskId = meta.dmRequests.firstHereId}
								<button
									type="button"
									class="chat-details-link chat-details-warn"
									onclick={() => onJumpToMessage(firstAskId)}
								>
									<Bell class="size-3.5 shrink-0" aria-hidden="true" />
									<span>{meta.dmRequests.hereLabel}</span>
								</button>
							{/if}
							{#if meta.dmRequests.hereLabel && meta.dmRequests.elsewhereLabel}
								<span aria-hidden="true">·</span>
							{/if}
							{#if meta.dmRequests.elsewhereLabel}
								<a
									href="{resolve(inboxHrefParts.pathname)}{inboxHrefParts.suffix}"
									class="chat-details-link"
								>
									{meta.dmRequests.elsewhereLabel}
								</a>
							{/if}
						</span>
					{:else if meta.dmPeer.presenceWord}
						<span>{meta.dmPeer.presenceWord}</span>
					{/if}
				</dd>
			</div>
		{/if}
	{:else}
		{#if meta.description}
			<div class="chat-details-row">
				<dt>{meta.isAgentPair ? 'Kind' : 'Topic'}</dt>
				<dd>{meta.description}</dd>
			</div>
		{/if}
		{#if meta.projectLink}
			<div class="chat-details-row">
				<dt>Project</dt>
				<dd>
					<a
						href={resolve(meta.projectLink.href as '/projects')}
						class="chat-details-link"
						data-testid="details-project-link"
					>
						<Folder class="size-3.5 shrink-0" aria-hidden="true" />
						<span>{meta.projectLink.name}</span>
					</a>
				</dd>
			</div>
		{/if}
		{#if meta.followsLabel}
			<div class="chat-details-row">
				<dt>Scope</dt>
				<dd>Follows {meta.followsLabel}</dd>
			</div>
		{/if}
		{#if meta.membersLabel}
			<div class="chat-details-row">
				<dt>Members</dt>
				<dd>
					<button
						type="button"
						class="chat-details-link"
						aria-expanded={showMembers}
						data-testid="details-members-button"
						onclick={(event) => onToggleMembers(event.currentTarget)}
					>
						{meta.membersLabel}
					</button>
				</dd>
			</div>
		{/if}
		{#if meta.archived}
			<div class="chat-details-row">
				<dt>Status</dt>
				<dd>Archived</dd>
			</div>
		{/if}
	{/if}
</dl>

<style>
	.chat-details {
		flex: 1 0 100%;
		width: 100%;
		display: grid;
		gap: 4px;
		margin-top: 4px;
		padding-top: 8px;
		border-top: 1px solid var(--line);
		font-size: 0.875rem;
		line-height: 1.45;
		min-width: 0;
	}
	.chat-details-row {
		display: grid;
		grid-template-columns: minmax(4.5rem, 5.5rem) minmax(0, 1fr);
		align-items: baseline;
		gap: 8px;
		min-width: 0;
	}
	.chat-details dt {
		color: var(--fg-muted);
		font-weight: 500;
	}
	.chat-details dd {
		min-width: 0;
		overflow-wrap: anywhere;
		color: var(--fg-secondary);
	}
	.chat-details-readas {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		font-weight: 600;
		color: var(--fg);
	}
	.chat-details-status {
		display: inline-flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 6px;
	}
	.chat-details-link {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		max-width: 100%;
		padding: 0;
		border: 0;
		border-radius: 4px;
		background: transparent;
		color: var(--fg);
		font: inherit;
		text-decoration: underline;
		text-decoration-color: color-mix(in srgb, currentColor 55%, transparent);
		text-underline-offset: 3px;
		cursor: pointer;
	}
	.chat-details-link:hover {
		text-decoration-color: currentColor;
	}
	.chat-details-link:focus-visible {
		outline: 2px solid var(--focus);
		outline-offset: 2px;
	}
	.chat-details-warn :global(svg) {
		color: var(--tone-warn-ink, var(--warning-text));
	}
	@media (max-width: 639px), (pointer: coarse) {
		.chat-details {
			gap: 2px;
		}
		.chat-details-row {
			grid-template-columns: minmax(4rem, 5rem) minmax(0, 1fr);
			align-items: center;
			min-height: 32px;
		}
		.chat-details-link {
			min-height: 44px;
		}
	}
	@media (max-width: 359px) {
		.chat-details-row {
			grid-template-columns: minmax(0, 1fr);
			gap: 2px;
		}
	}
</style>
