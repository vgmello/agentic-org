import { describe, expect, it } from 'vitest';
import { buildActionEntries } from './command-palette-entries';

const ids = (access: { canHire: boolean; canAddPerson: boolean }) =>
	buildActionEntries(() => {}, access).map((e) => e.id);

describe('buildActionEntries by what the viewer may start', () => {
	it('offers neither Hire an agent nor Add a person to a plain member', () => {
		const found = ids({ canHire: false, canAddPerson: false });
		expect(found).not.toContain('act-hire-agent');
		expect(found).not.toContain('act-add-person');
	});
	it('offers Hire alone to a team lead, and both to the owner', () => {
		const lead = ids({ canHire: true, canAddPerson: false });
		expect(lead).toContain('act-hire-agent');
		expect(lead).not.toContain('act-add-person');
		const owner = ids({ canHire: true, canAddPerson: true });
		expect(owner).toContain('act-hire-agent');
		expect(owner).toContain('act-add-person');
	});
});
