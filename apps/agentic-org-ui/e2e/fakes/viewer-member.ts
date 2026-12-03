// Test composition for src/lib/platform/auth/viewer-member.ts: the mocked organization has no signed-in account that
// links to a member, so its viewer is the fixture owner `you` (poc-dataset). `?mock=viewer` makes the viewer someone
// who is not a member; `?mock=as-sam` makes it Sam (an agent who leads Engineering);
// `?mock=as-leo` makes it Leo, a plain person who leads no team.
import { mockMode } from './mock-mode';

export const viewerMemberId = (): string => {
	const tokens = mockMode().split(',');
	return tokens.includes('as-sam')
		? 'sam'
		: tokens.includes('as-leo')
			? 'leo'
			: mockMode().includes('viewer')
				? 'nobody'
				: 'you';
};
