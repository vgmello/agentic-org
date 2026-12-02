// What other screens reuse from the Inbox.
export { inboxApi, type InboxApi } from './api';
export { executeDecisionAction } from './decisions';
export { deriveTriageItems, type TriageItem } from './features/triage/triage-model';
export { openCount, openItems } from './items';
export { OpenInboxFence } from './open-inbox-fence';
export { isOpenMailboxReference, type OpenMailboxCoverage } from './open-mailbox';
export {
	deriveDecisionSpotlight,
	isDenyAction,
	type SpotlightCell,
	type SpotlightDecision,
	type SpotlightPrimaryAction,
	type SpotlightSecondaryAction
} from './spotlight';
export type { InboxItem, InboxRequest, SnoozedChatCoverage } from './types';
