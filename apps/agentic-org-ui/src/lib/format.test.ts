import { describe, expect, it } from 'vitest';
import { badgeInitials, initialsOf } from './format';

describe('initialsOf', () => {
	it('never derives initials from unresolved UUIDs', () => {
		const id = '99153d0c-4e12-7c9b-915c-ab6f55197b4d';
		expect(initialsOf(id)).toBe('?');
		expect(badgeInitials(id)).toBe('?');
		expect(badgeInitials('Former Member')).toBe('FM');
	});
	it('uses the first letter of the first and last word', () => {
		expect(initialsOf('Northwind Labs')).toBe('NL');
		expect(initialsOf('Acme')).toBe('A');
		expect(initialsOf('  Inês  Duarte  ')).toBe('ID');
		expect(initialsOf('')).toBe('?');
	});
});
