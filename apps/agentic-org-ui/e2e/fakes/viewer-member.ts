// Test composition for src/lib/platform/auth/viewer-member.ts: the mocked organization has no signed-in account that
// links to a member, so its viewer is the fixture owner `you` (poc-dataset). `?mock=viewer` makes the viewer someone
// who is not a member; `?mock=as-sam` makes it the plain member Sam.
import { mockMode } from './mock-mode';

export const viewerMemberId = (): string => {
	const tokens = mockMode().split(',');
	return tokens.includes('as-sam') ? 'sam' : mockMode().includes('viewer') ? 'nobody' : 'you';
};
