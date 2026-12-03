// Test composition for src/lib/platform/auth/viewer-member.ts: the mocked organization has no signed-in account that
// links to a member, so its viewer is the fixture owner `you` (poc-dataset). `?mock=viewer` makes the viewer a
// plain member instead.
import { mockMode } from './mock-mode';

export const viewerMemberId = (): string => (mockMode().includes('viewer') ? 'nobody' : 'you');
