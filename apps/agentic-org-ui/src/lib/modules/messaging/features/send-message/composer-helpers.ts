import {
	markInterruptedUploads,
	revokeStagedPreviews,
	type StagedAttachment
} from '$lib/components/attachments/model';
import {
	attachmentRefLabels,
	deleteAttachmentRefTokenBeforeCaret,
	insertAttachmentRefTokens,
	labelledAttachmentIds,
	relabelAttachmentMap,
	renumberAttachmentRefTokens
} from '$lib/components/attachments/ref-tokens';
import type { DraftText } from '$lib/modules/messaging/drafts/store';
import type { ChatContext } from '$lib/modules/messaging/engine';
import {
	channelAt,
	channelOptions,
	mentionAt,
	mentionOptions,
	sendsOnKey,
	slashSuggestions,
	type ChannelOption,
	type ChannelQuery,
	type MentionOption,
	type MentionQuery,
	type SlashCommandDef
} from '$lib/modules/messaging/model';
import {
	CHAT_LIMITS,
	type AnnouncementReason,
	type Conversation
} from '$lib/modules/messaging/types';

export interface ComposerAssistState {
	at: MentionQuery | undefined;
	hash: ChannelQuery | undefined;
	mentions: MentionOption[];
	channelHits: ChannelOption[];
	slashes: SlashCommandDef[];
	popup: 'mention' | 'channel' | 'slash' | undefined;
	count: number;
	activeIndex: number;
}

export function computeComposerAssist(input: {
	text: string;
	caret: number;
	picked: number;
	dismissed: boolean;
	allowCommands: boolean;
	announcement: AnnouncementReason | '' | undefined;
	ctx: ChatContext;
	conversation: Conversation;
	channels: readonly Conversation[];
}): ComposerAssistState {
	const at = mentionAt(input.text, input.caret, input.allowCommands);
	const hash = !at ? channelAt(input.text, input.caret) : undefined;
	const mentions =
		at && !input.dismissed
			? mentionOptions(input.ctx, input.conversation, at.query, { agentsOnly: at.agentsOnly })
			: [];
	const channelHits =
		hash && !input.dismissed ? channelOptions(input.channels, input.conversation, hash.query) : [];
	const slashes =
		input.allowCommands && !input.dismissed && !at && !hash && input.announcement === undefined
			? slashSuggestions(input.text)
			: [];
	const popup: ComposerAssistState['popup'] = mentions.length
		? 'mention'
		: channelHits.length
			? 'channel'
			: slashes.length
				? 'slash'
				: undefined;
	const count =
		popup === 'mention'
			? mentions.length
			: popup === 'channel'
				? channelHits.length
				: popup === 'slash'
					? slashes.length
					: 0;
	return {
		at,
		hash,
		mentions,
		channelHits,
		slashes,
		popup,
		count,
		activeIndex: count > 0 ? input.picked % count : 0
	};
}

export type ComposerKeyAction =
	| { kind: 'delete_ref'; text: string; caret: number; deletedLabel: string }
	| { kind: 'move_pick'; nextPicked: number }
	| { kind: 'pick_active' }
	| { kind: 'dismiss' }
	| { kind: 'send' }
	| undefined;

export function resolveComposerKeyAction(
	e: KeyboardEvent,
	input: {
		text: string;
		selectionStart: number;
		selectionEnd: number;
		staged: readonly StagedAttachment[];
		popup: ComposerAssistState['popup'];
		popupCount: number;
		picked: number;
		enterSends: boolean;
	}
): ComposerKeyAction {
	if (e.key === 'Backspace' && !e.isComposing && !e.defaultPrevented && input.staged.length > 0) {
		const deleted = deleteAttachmentRefTokenBeforeCaret(
			input.text,
			input.selectionStart,
			input.selectionEnd,
			attachmentRefLabels(input.staged)
		);
		if (deleted) return { kind: 'delete_ref', ...deleted };
	}
	if (input.popup && !e.isComposing && !((e.metaKey || e.ctrlKey) && e.key === 'Enter')) {
		if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
			return {
				kind: 'move_pick',
				nextPicked:
					(input.picked + (e.key === 'ArrowDown' ? 1 : -1) + input.popupCount) % input.popupCount
			};
		}
		if (e.key === 'Enter' || e.key === 'Tab') return { kind: 'pick_active' };
		if (e.key === 'Escape') return { kind: 'dismiss' };
	}
	if (sendsOnKey(e, input.enterSends)) return { kind: 'send' };
	return undefined;
}

export function createComposerDraftCache() {
	const texts: Record<string, string> = {};
	const attachments: Record<string, StagedAttachment[]> = {};
	return {
		saveOutgoing(
			key: string,
			draft: DraftText | undefined,
			text: string,
			staged: StagedAttachment[],
			interrupted?: StagedAttachment[]
		) {
			const outgoing = interrupted ?? markInterruptedUploads(staged);
			if (draft) {
				if (outgoing.length) draft.writeAttachments?.(outgoing);
			} else {
				texts[key] = text;
				attachments[key] = outgoing;
			}
		},
		read(key: string, draft: DraftText | undefined) {
			return {
				text: draft ? draft.read() : (texts[key] ?? ''),
				staged: draft?.readAttachments ? draft.readAttachments() : (attachments[key] ?? [])
			};
		},
		writeStaged(key: string, draft: DraftText | undefined, next: StagedAttachment[]) {
			if (draft?.writeAttachments) draft.writeAttachments(next);
			else attachments[key] = next;
		},
		clearSent(key: string, clearDraft: (() => void) | undefined, submitted: StagedAttachment[]) {
			if (clearDraft) clearDraft();
			else {
				texts[key] = '';
				attachments[key] = [];
				revokeStagedPreviews(submitted);
			}
		},
		clearAll(
			lastDraft: DraftText | undefined,
			currentStaged: StagedAttachment[]
		): StagedAttachment[] {
			for (const key of Object.keys(attachments)) {
				revokeStagedPreviews(attachments[key]);
				delete attachments[key];
			}
			if (!lastDraft && currentStaged.length) {
				revokeStagedPreviews(currentStaged);
				return [];
			}
			return currentStaged;
		}
	};
}

export function applyAddedAttachmentRefs(input: {
	text: string;
	selectionStart: number;
	selectionEnd: number;
	fieldUsed: boolean;
	added: readonly StagedAttachment[];
	all: readonly StagedAttachment[];
}): { text: string; caret: number } | undefined {
	const labels = attachmentRefLabels(input.all);
	const addedIds = new Set(input.added.map((item) => item.localId));
	const insertedLabels = input.all
		.map((item, idx) => (addedIds.has(item.localId) ? labels[idx] : undefined))
		.filter((label): label is string => Boolean(label));
	if (!insertedLabels.length) return undefined;
	const start = input.fieldUsed ? input.selectionStart : input.text.length;
	const end = input.fieldUsed ? input.selectionEnd : input.text.length;
	return insertAttachmentRefTokens(input.text, start, end, insertedLabels);
}

export function applyRemovedAttachmentRefs(
	text: string,
	before: readonly StagedAttachment[],
	after: readonly StagedAttachment[]
): string {
	const map = relabelAttachmentMap(labelledAttachmentIds(before), labelledAttachmentIds(after));
	return renumberAttachmentRefTokens(text, map);
}

export function composerValidationError(input: {
	announcement: AnnouncementReason | '' | undefined;
	hasPendingUploads: boolean;
	hasFailedUploads: boolean;
	body: string;
	readyAttachmentCount: number;
}): { error?: string; empty?: boolean } {
	if (input.announcement === '') {
		return { error: 'Choose a reason for your announcement.' };
	}
	if (input.hasPendingUploads) {
		return { error: 'Wait for attachments to finish uploading before sending.' };
	}
	if (input.hasFailedUploads) {
		return { error: 'Retry or remove failed attachments before sending.' };
	}
	if (input.body === '' && input.readyAttachmentCount === 0) {
		return { empty: true };
	}
	if (new TextEncoder().encode(input.body).byteLength > CHAT_LIMITS.bodyMax) {
		return { error: 'That message is too long. Shorten it or attach it as a file.' };
	}
	return {};
}
