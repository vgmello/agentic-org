import type { AttachmentMeta } from '$lib/modules/messaging/types';

export type {
	AskOption,
	AskQuestion,
	AttachmentMeta,
	ChatAccepted,
	ChatCall,
	ChatCallStatus,
	ChatMessage,
	ChatSnapshot,
	ChatState,
	Conversation,
	MuteMode,
	Presence,
	QuestionAnswer,
	QuestionType,
	Reaction,
	Withdrawal
} from '$lib/modules/messaging/types';

/** 'delivered': the office confirmed it; the row stays until a snapshot holds the server copy. */
export type PendingDeliveryStatus = 'sending' | 'failed' | 'unknown' | 'checking' | 'delivered';

export interface PendingMessage {
	key: number;
	/** Kept across a Retry, so a message the office already has is not posted twice. */
	change_id: string;
	/** The id the office gave the accepted message; the row stays until the snapshot holds it. */
	delivered_id?: string;
	conversation_id: string;
	thread_root_id?: string;
	also_in_channel?: boolean;
	body: string;
	/** Captured once when the composer submits; never advances with the screen clock. */
	created_at: string;
	attachments: string[];
	attachment_ids?: readonly string[];
	attachment_meta?: readonly AttachmentMeta[];
	status: PendingDeliveryStatus;
	error?: string;
}

export type ChatPanelKind = 'thread' | 'members' | 'pins';

export interface ChatLocation {
	conversation?: string;
	message?: string;
	thread?: string;
	view?: string;
	query?: string;
}
