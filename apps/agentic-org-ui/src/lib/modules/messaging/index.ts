// Intentional public surface; legacy API composition and mock internals stay private.
export { commandForm, turnForm, type CommandEnv, type CommandForm } from './commands';
export {
	OFFICE,
	SYSTEM_NO_REPLY,
	answerText,
	optionsOf,
	questionsOf,
	type ChatContext
} from './engine';
export {
	SYSTEM_NAME,
	browseChannels,
	cannotRunFor,
	cannotRunWords,
	chatContext,
	composerState,
	conversationView,
	inMainTimeline,
	dayLabel,
	handoffOutcome,
	locate,
	nameOf,
	outcomeWords,
	parseChatLocation,
	parseSearch,
	parseSlash,
	pinsIn,
	presenceOf,
	withChatPresence,
	repliesTo,
	requiredWords,
	searchMessages,
	sidebar,
	titleOf,
	typingWords,
	unreadIn,
	whoOf,
	type BrowseRow,
	type ChatView,
	type ComposerState,
	type ConversationView,
	type Sidebar
} from './model';
export type { ChatSnapshotOptions } from './api';
export {
	CHAT_LIMITS,
	type AskOption,
	type AskQuestion,
	type ChatCall,
	type ChatCallStatus,
	type ChatMessage,
	type ChatSnapshot,
	type ChatState,
	type ComposerSendOptions,
	type Conversation,
	type LinkedChatThread,
	type MuteMode,
	type QuestionAnswer,
	type Reaction
} from './types';
export { provideDraftStore, useDraftStore, useOptionalDraftStore } from './drafts/context';

export { messageRows, type MessageRows } from './row-data';

export { RowActivity } from './row-activity.svelte';
export {
	ConversationAccessFence,
	type ConversationReadTicket,
	type ObserveListingResult,
	type ReconcileAuthorizedResult
} from './conversation-access-fence';
export {
	decodeChatConversation,
	decodeChatMessage,
	type DecodedChatConversation,
	type DecodedChatMessage
} from './http-wire';
export {
	clearClosedDms,
	closeDmLocal,
	conversationWatermark,
	readClosedDms,
	reconcileClosedDms,
	reopenDmLocal,
	shouldAutoReopenClosedDm,
	type ClosedDmEntry,
	type ClosedDmMap,
	type ClosedDmWatermark
} from './closed-dms';
