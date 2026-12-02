import type { InboxRequest } from './types';

export function requestAction(params: {
	base: string;
	msgId: string;
	request: InboxRequest;
	rawSource?: string;
	choices?: { id: string; label: string }[];
	newId: () => string;
}): { path: string; body: unknown; outcome: string } {
	const { base, msgId, request, rawSource, choices, newId } = params;
	switch (request.type) {
		case 'approve':
			return {
				path: `${base}/chat/answer`,
				body: { ask_id: msgId, option_id: 'approve' },
				outcome: 'Approved'
			};
		case 'deny':
			return {
				path: `${base}/chat/answer`,
				body: { ask_id: msgId, option_id: 'reject', text: request.reason },
				outcome: `Denied: ${request.reason}`
			};
		case 'choose': {
			const label = choices?.find((c) => c.id === request.choice)?.label ?? request.choice;
			return {
				path: `${base}/chat/answer`,
				body: { ask_id: msgId, option_id: request.choice },
				outcome: `Decided: ${label}`
			};
		}
		case 'reply':
			if (rawSource === 'mailbox') {
				return {
					path: `${base}/chat/reply`,
					body: { id: newId(), to_id: msgId, body: request.text },
					outcome: 'Replied'
				};
			}
			return {
				path: `${base}/chat/answer`,
				body: { ask_id: msgId, text: request.text },
				outcome: 'Answered'
			};
		case 'dismiss':
			return {
				path: `${base}/chat/done`,
				body: { id: msgId },
				outcome: 'Dismissed'
			};
	}
}
