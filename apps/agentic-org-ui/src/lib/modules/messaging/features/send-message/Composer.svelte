<script lang="ts">
	import { onDestroy, tick, untrack } from 'svelte';
	import { stagedToAttachmentMeta, type StagedAttachment } from '$lib/components/attachments/model';
	import { subscribeAttachmentsSessionEnded } from '$lib/platform/http/attachments-runtime';
	import type { DraftText } from '../../drafts/store';
	import type { ChatContext } from '$lib/modules/messaging/engine';
	import {
		applyChannel,
		applyMention,
		cannotRunFor,
		cannotRunWords,
		parseSlash,
		type SlashCommandDef
	} from '$lib/modules/messaging/model';
	import {
		CHAT_LIMITS,
		type AnnouncementReason,
		type ComposerSendOptions,
		type Conversation
	} from '$lib/modules/messaging/types';
	import AnnouncementOptions from './AnnouncementOptions.svelte';
	import {
		applyAddedAttachmentRefs,
		applyRemovedAttachmentRefs,
		composerValidationError,
		computeComposerAssist,
		createComposerDraftCache,
		resolveComposerKeyAction
	} from './composer-helpers';
	import ComposerAssistPopup from './ComposerAssistPopup.svelte';
	import ComposerAttachments, { fileDropZone } from './ComposerAttachments.svelte';
	import ComposerFooter from './ComposerFooter.svelte';

	/**
	 * The message box (CHAT-14 / T-A774): `@` mentions, `#` channels, `/` commands,
	 * inline `[Image 1]`/`[File 1]` attachment reference tokens, and Enter / ⌘+Enter sending.
	 */
	let {
		placeholder,
		canWrite,
		note,
		cannotRun = [],
		conversation,
		channels = [],
		ctx,
		resetKey,
		draft,
		alsoIn,
		allowAnnouncement = false,
		allowCommands = true,
		onsend
	}: {
		placeholder: string;
		canWrite: boolean;
		note?: string;
		cannotRun?: readonly string[];
		conversation: Conversation;
		channels?: readonly Conversation[];
		ctx: ChatContext;
		resetKey: string;
		draft?: DraftText;
		alsoIn?: string;
		allowAnnouncement?: boolean;
		allowCommands?: boolean;
		onsend: (
			text: string,
			options: ComposerSendOptions
		) => Promise<boolean | void> | boolean | void;
	} = $props();

	const draftCache = createComposerDraftCache();
	let attachButton = $state<HTMLButtonElement>();
	let attachmentsBar = $state<ReturnType<typeof ComposerAttachments> | undefined>();
	let text = $state('');
	let caret = $state(0);
	let picked = $state(0);
	let dismissed = $state(false);
	let staged = $state<StagedAttachment[]>([]);
	let dragging = $state(false);
	let alsoInChannel = $state(false);
	let announcement = $state<AnnouncementReason | '' | undefined>();
	let busy = $state(false);
	let box = $state<HTMLTextAreaElement | undefined>();
	let enterSends = $state(true);
	let fieldUsed = false;
	let lastKey = '';
	let lastDraft: DraftText | undefined;
	let error = $state<string | undefined>();
	let unknownCommand = $state(false);
	let refAnnouncement = $state('');

	try {
		enterSends = globalThis.localStorage?.getItem('agentic-org.chat.enterSends') !== '0';
	} catch {
		/* default */
	}
	const setEnterSends = (on: boolean) => {
		enterSends = on;
		try {
			globalThis.localStorage?.setItem('agentic-org.chat.enterSends', on ? '1' : '0');
		} catch {
			/* session only */
		}
	};
	const clearError = () => ((error = undefined), (unknownCommand = false));

	function handleSessionEnded() {
		attachmentsBar?.clear(true);
		staged = draftCache.clearAll(lastDraft, []);
	}

	const unsubscribeSessionEnded = subscribeAttachmentsSessionEnded(handleSessionEnded);
	onDestroy(() => {
		unsubscribeSessionEnded();
		staged = draftCache.clearAll(lastDraft, staged);
	});

	// Conversation drafts live here. Thread drafts are supplied by the retained shell.
	$effect(() => {
		const key = resetKey;
		const nextDraft = draft;
		untrack(() => {
			if (lastKey === key && lastDraft === nextDraft) return;
			if (lastKey) {
				draftCache.saveOutgoing(
					lastKey,
					lastDraft,
					text,
					staged,
					attachmentsBar?.interruptUploads()
				);
			}
			lastKey = key;
			lastDraft = nextDraft;
			const restored = draftCache.read(key, nextDraft);
			text = restored.text;
			staged = restored.staged;
			if (nextDraft && text) void restoreCaret(nextDraft, text);
			alsoInChannel = false;
			announcement = undefined;
			dismissed = false;
			dragging = false;
			fieldUsed = false;
			error = undefined;
			unknownCommand = false;
			refAnnouncement = '';
		});
	});

	async function restoreCaret(restored: DraftText, value: string) {
		await tick();
		if (draft !== restored || text !== value || !box) return;
		caret = value.length;
		box.setSelectionRange(caret, caret);
	}

	const assist = $derived(
		computeComposerAssist({
			text,
			caret,
			picked,
			dismissed,
			allowCommands,
			announcement,
			ctx,
			conversation,
			channels
		})
	);
	const readyIds = $derived(
		staged.filter((item) => item.status === 'ready' && item.uploadId).map((item) => item.uploadId!)
	);
	const hasPendingUploads = $derived(staged.some((item) => item.status === 'uploading'));
	const hasFailedUploads = $derived(staged.some((item) => item.status === 'error'));
	const canSend = $derived(
		!busy &&
			announcement !== '' &&
			!hasPendingUploads &&
			!hasFailedUploads &&
			(text.trim() !== '' || readyIds.length > 0)
	);

	function setTextAndCaret(nextText: string, nextCaret: number, focus = true) {
		text = nextText;
		draft?.write(nextText);
		queueMicrotask(() => {
			if (focus) box?.focus();
			box?.setSelectionRange(nextCaret, nextCaret);
			caret = nextCaret;
		});
	}

	function handleAttachmentsAdded(
		added: readonly StagedAttachment[],
		all: readonly StagedAttachment[]
	) {
		const next = applyAddedAttachmentRefs({
			text,
			selectionStart: box?.selectionStart ?? text.length,
			selectionEnd: box?.selectionEnd ?? text.length,
			fieldUsed,
			added,
			all
		});
		if (!next) return;
		fieldUsed = true;
		setTextAndCaret(next.text, next.caret);
	}

	function handleAttachmentRemoved(
		_removed: StagedAttachment,
		before: readonly StagedAttachment[],
		after: readonly StagedAttachment[]
	) {
		const nextText = applyRemovedAttachmentRefs(text, before, after);
		if (nextText === text) return;
		text = nextText;
		draft?.write(nextText);
		caret = Math.min(caret, nextText.length);
	}

	function pickMention(handle: string) {
		if (!assist.at) return;
		const next = applyMention(text, assist.at, caret, handle);
		setTextAndCaret(next.text, next.caret);
		picked = 0;
	}

	function pickChannel(name: string) {
		if (!assist.hash) return;
		const next = applyChannel(text, assist.hash, caret, name);
		setTextAndCaret(next.text, next.caret);
		picked = 0;
	}

	function pickSlash(cmd: SlashCommandDef) {
		picked = 0;
		const after = text.slice(caret).trim();
		if (cmd.immediate && after === '') {
			text = `/${cmd.name}`;
			draft?.write(text);
			dismissed = true;
			void send();
			return;
		}
		const inserted = cmd.insert ?? `/${cmd.name} `;
		setTextAndCaret(inserted, inserted.length);
		dismissed = false;
	}

	async function send(asMessage = false) {
		const body = text.trim();
		if (!canWrite || busy) return;
		const validation = composerValidationError({
			announcement,
			hasPendingUploads,
			hasFailedUploads,
			body,
			readyAttachmentCount: readyIds.length
		});
		if (validation.error) {
			error = validation.error;
			return;
		}
		if (validation.empty) return;
		const slash =
			!allowCommands || asMessage || announcement || body === '' ? undefined : parseSlash(text);
		if (slash && !slash.ok && slash.unknown) {
			error = slash.message;
			unknownCommand = true;
			return;
		}
		error = undefined;
		unknownCommand = false;
		busy = true;
		const key = resetKey;
		const sendingDraft = draft;
		const clearDraft = sendingDraft?.clearOnSuccess();
		const submittedText = text;
		const submittedStaged = staged;
		const attachmentIds = readyIds;
		const attachmentNames = submittedStaged.map((item) => item.filename);
		const attachmentMeta = stagedToAttachmentMeta(
			submittedStaged,
			ctx.actor,
			new Date().toISOString()
		);
		let openedCommand = false;
		try {
			if (
				(await onsend(submittedText, {
					alsoInChannel,
					attachments: attachmentNames,
					attachmentIds,
					attachmentMeta,
					asMessage: asMessage || !!announcement || !allowCommands,
					announcementReason: announcement || undefined
				})) === false
			) {
				return;
			}
			openedCommand = !!slash?.ok;
			draftCache.clearSent(key, clearDraft, submittedStaged);
			if (key === resetKey && sendingDraft === draft && text === submittedText) {
				text = '';
				attachmentsBar?.clear(false);
				staged = [];
				alsoInChannel = false;
				announcement = undefined;
				fieldUsed = false;
			}
		} finally {
			busy = false;
			void tick().then(() => {
				if (key === resetKey && sendingDraft === draft && !openedCommand) box?.focus();
			});
		}
	}

	function onkeydown(e: KeyboardEvent) {
		const action = resolveComposerKeyAction(e, {
			text,
			selectionStart: box?.selectionStart ?? caret,
			selectionEnd: box?.selectionEnd ?? caret,
			staged,
			popup: assist.popup,
			popupCount: assist.count,
			picked,
			enterSends
		});
		if (!action) return;
		e.preventDefault();
		if (action.kind === 'delete_ref') {
			setTextAndCaret(action.text, action.caret);
			refAnnouncement = `${action.deletedLabel} is no longer referenced in your message. It still sends; remove it from the attachments to leave it out.`;
		} else if (action.kind === 'move_pick') {
			picked = action.nextPicked;
		} else if (action.kind === 'pick_active') {
			if (assist.popup === 'mention') pickMention(assist.mentions[assist.activeIndex].handle);
			else if (assist.popup === 'channel') pickChannel(assist.channelHits[assist.activeIndex].name);
			else if (assist.popup === 'slash') pickSlash(assist.slashes[assist.activeIndex]);
		} else if (action.kind === 'dismiss') {
			dismissed = true;
		} else if (action.kind === 'send') {
			void send();
		}
	}

	const bindDropZone = fileDropZone({
		canDrop: () => canWrite && !busy,
		onDragging: (active) => (dragging = active),
		onFiles: (files) => attachmentsBar?.addFiles(files)
	});
	const track = () => {
		caret = box?.selectionStart ?? text.length;
		dismissed = false;
		picked = 0;
	};
	const rows = $derived(Math.min(8, Math.max(2, text.split('\n').length)));
	const mentionBlocked = $derived(
		canWrite && cannotRun.length ? cannotRunFor(ctx, conversation, text, cannotRun) : []
	);
	const displayNote = $derived(
		note ?? (mentionBlocked.length ? cannotRunWords(ctx, mentionBlocked[0]) : undefined)
	);
</script>

<div
	{@attach bindDropZone}
	class="chat-compose border-t border-line bg-surface-sunken/30 px-4 py-3 transition-colors motion-reduce:transition-none {dragging
		? 'ring-2 ring-inset ring-focus bg-surface-raised'
		: ''}"
>
	{#if displayNote}<p
			class="mb-2 text-sm/6 {canWrite ? 'text-info-text-strong' : 'text-fg-secondary'}"
			data-testid="composer-note"
			aria-live="polite"
		>
			{displayNote}
		</p>{/if}
	{#if canWrite}
		<div class="relative">
			{#if assist.popup}
				<ComposerAssistPopup
					{resetKey}
					kind={assist.popup}
					mentions={assist.mentions}
					channels={assist.channelHits}
					slashes={assist.slashes}
					activeIndex={assist.activeIndex}
					onPickMention={pickMention}
					onPickChannel={pickChannel}
					onPickSlash={pickSlash}
				/>
			{/if}
			<label class="sr-only" for="composer-{resetKey}">{placeholder}</label>
			<textarea
				id="composer-{resetKey}"
				bind:this={box}
				bind:value={text}
				aria-invalid={error ? true : undefined}
				aria-describedby={error ? `composer-error-${resetKey}` : undefined}
				aria-autocomplete="list"
				aria-controls={assist.popup ? `composer-popup-${resetKey}` : undefined}
				aria-activedescendant={assist.popup
					? `composer-opt-${resetKey}-${assist.activeIndex}`
					: undefined}
				{rows}
				{placeholder}
				maxlength={CHAT_LIMITS.bodyMax}
				disabled={busy}
				{onkeydown}
				onpointerdown={() => (fieldUsed = true)}
				onpaste={(event) => {
					fieldUsed = true;
					void attachmentsBar?.handlePaste(event);
				}}
				oninput={(event) => {
					fieldUsed = true;
					draft?.write(event.currentTarget.value);
					clearError();
					track();
				}}
				onclick={track}
				onkeyup={(e) =>
					e.key === 'Escape' || (e.key.startsWith('Arrow') && assist.popup) ? undefined : track()}
				class="w-full resize-none rounded-md bg-surface px-3 py-2 text-sm/6 text-fg outline-1 -outline-offset-1 outline-field-border placeholder:text-fg-subtle focus-visible:outline-2 focus-visible:outline-focus"
				data-testid="composer"></textarea>
			<span class="sr-only" aria-live="polite" data-testid="composer-ref-live"
				>{refAnnouncement}</span
			>
		</div>
		{#if error}<p id="composer-error-{resetKey}" class="mt-2 text-sm/6 text-danger" role="alert">
				<span>{error}</span>{#if unknownCommand}<button
						type="button"
						class="ml-1 font-semibold underline"
						disabled={busy}
						onclick={() => void send(true)}>Send as message</button
					>{/if}
			</p>{/if}
		<ComposerAttachments
			bind:this={attachmentsBar}
			bind:items={staged}
			disabled={busy}
			{resetKey}
			{attachButton}
			showRefTags={true}
			onItemsChange={(next) => draftCache.writeStaged(resetKey, draft, next)}
			onAdded={handleAttachmentsAdded}
			onRemoved={handleAttachmentRemoved}
		/>
		{#if allowAnnouncement && conversation.kind === 'channel'}
			<AnnouncementOptions
				bind:value={announcement}
				disabled={busy}
				invalid={announcement === '' && !!error}
				onchange={clearError}
			/>
		{/if}
		<ComposerFooter
			{allowCommands}
			{enterSends}
			{alsoIn}
			bind:alsoInChannel
			{canSend}
			bind:attachButton
			onAttach={() => attachmentsBar?.openPicker()}
			onEnterSendsChange={setEnterSends}
			onSend={() => void send()}
		/>
	{/if}
</div>

<style>
	@media (width < 640px), (height <= 32rem) {
		textarea {
			max-block-size: min(128px, calc(100dvh - var(--chat-header-height, 4rem)));
		}
	}
	@media (height <= 320px) {
		textarea {
			max-block-size: min(128px, calc(100dvh - 104px));
		}
	}
</style>
