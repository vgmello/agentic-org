import { describe, expect, it } from 'vitest';
import { workLinkRef } from './work-link-ref';

describe('workLinkRef', () => {
	it('returns the key of a plain work link', () => {
		expect(workLinkRef('/work/T-1', '/work/')).toBe('T-1');
	});
	it('decodes a percent-encoded key', () => {
		expect(workLinkRef('/work/T%2D1', '/work/')).toBe('T-1');
	});
	it('does not throw and does not intercept a malformed percent', () => {
		expect(() => workLinkRef('/work/T-%E0%A4%A', '/work/')).not.toThrow();
		expect(workLinkRef('/work/T-%E0%A4%A', '/work/')).toBeNull();
	});
	it('ignores malformed percents outside the prefix without decoding', () => {
		expect(workLinkRef('/other/%', '/work/')).toBeNull();
	});
	it('rejects empty and nested refs', () => {
		expect(workLinkRef('/work/', '/work/')).toBeNull();
		expect(workLinkRef('/work/a/b', '/work/')).toBeNull();
		expect(workLinkRef('/work/a%2Fb', '/work/')).toBeNull();
	});
});
