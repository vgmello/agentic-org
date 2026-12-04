/** Why a message reached the viewer's Chat inbox (unknown future values stay absent). */
export type DeliveredBecause =
	'addressed' | 'thread_reply' | 'mention' | 'announcement' | 'answer_candidate';

const reasons = new Set<string>([
	'addressed',
	'thread_reply',
	'mention',
	'announcement',
	'answer_candidate'
]);

export function decodeDeliveredBecause(raw: unknown): DeliveredBecause | undefined {
	return typeof raw === 'string' && reasons.has(raw) ? (raw as DeliveredBecause) : undefined;
}
